// Package chat is `orchestra chat`: talk to any player from the terminal
// (orchestra/chat.py).
//
// One prompt runs one turn and exits. With no prompt it opens a conversation that keeps
// the same backend session until you type /exit. Ctrl+C during a turn stops that turn
// (and kills the CLI's process tree); Ctrl+C at the prompt exits. A closed terminal, `kill`,
// Ctrl+\ and an output that nobody reads any more stop the turn too, and then end the program.
package chat

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/interrupt"
	"github.com/Adeel0-0/agent-orchestra/internal/players"
	"github.com/Adeel0-0/agent-orchestra/internal/registry"
)

// Options are `orchestra chat`'s arguments, plus hooks tests use to replace the terminal.
type Options struct {
	Agent      string
	Prompt     *string // nil opens a conversation; "-" reads the prompt from stdin
	Cwd        string  // "" means the current folder
	Model      string
	Permission string // "" means "edit"
	Resume     string // backend session id to continue
	JSON       bool   // one JSON event per line; approvals are denied

	// Lookup finds the player; nil means registry.Get. Health checks go through
	// registry.Check, so a test Spec sets Health to skip the executable lookup.
	Lookup func(id string) (registry.Spec, error)
	// Color forces colors on or off; nil detects a terminal and honours NO_COLOR.
	Color *bool
	// Interactive says whether stdin is a terminal that can answer approval prompts;
	// nil detects it. Non-interactive input always denies.
	Interactive *bool
	// Interrupts delivers Ctrl+C and the signals that end the program; nil catches them.
	Interrupts <-chan os.Signal
	// StopTimeout is how long a stopped turn may take to end; 0 means players.SendStopTimeout.
	StopTimeout time.Duration
}

// Exit codes, as in Python.
const (
	exitOK          = 0
	exitTurnFailed  = 1
	exitNotReady    = 2
	exitInterrupted = 130
)

// Run runs `orchestra chat` and returns the process exit code.
func Run(opts Options, stdin io.Reader, stdout, stderr io.Writer) int {
	cwd := opts.Cwd
	if cwd == "" {
		cwd = "."
	}
	if abs, err := filepath.Abs(cwd); err == nil {
		cwd = abs
	}
	if info, err := os.Stat(cwd); err != nil || !info.IsDir() {
		fmt.Fprintf(stderr, "[FAILED] Not a folder: %s\n", cwd)
		return exitNotReady
	}
	prompt := opts.Prompt
	if prompt != nil && *prompt == "-" {
		data, err := io.ReadAll(stdin)
		if err != nil {
			fmt.Fprintf(stderr, "[FAILED] %v\n", err)
			return exitNotReady
		}
		text := string(data)
		prompt = &text
	}
	permission := opts.Permission
	if permission == "" {
		permission = "edit"
	}

	lookup := opts.Lookup
	if lookup == nil {
		lookup = registry.Get
	}
	spec, err := lookup(opts.Agent)
	if err != nil {
		fmt.Fprintf(stderr, "[FAILED] %v\n", err)
		return exitNotReady
	}
	// Validate model, resume and project before health checks, with actionable errors.
	player, err := spec.New(players.Options{Cwd: cwd, Model: opts.Model, Permission: permission, SessionID: opts.Resume})
	if err != nil {
		fmt.Fprintf(stderr, "[FAILED] %v\n", err)
		return exitNotReady
	}
	if health := registry.Check(spec); !health.Ready() {
		problem := "not logged in"
		if health.Path == "" {
			problem = "not installed"
		}
		fmt.Fprintf(stderr, "%s is not ready: %s.\n", spec.DisplayName, problem)
		fmt.Fprintf(stderr, "  fix: %s\n", health.Fix)
		return exitNotReady
	}

	s := &session{player: player, asJSON: opts.JSON, out: stdout, errOut: stderr, lines: newLineReader(stdin), stopTimeout: opts.StopTimeout}
	if s.stopTimeout <= 0 {
		s.stopTimeout = players.SendStopTimeout
	}
	defer s.lines.close()
	s.interrupts = opts.Interrupts
	if s.interrupts == nil {
		signals, stop := interrupt.Catch()
		defer stop()
		s.interrupts = signals
		interrupt.KeepWriting()
		s.out = &watchedOutput{stdout, signals}
	}
	if !opts.JSON {
		s.renderer = NewRenderer(stdout, opts.Color, spec.LoginHint, cwd) // looks whether stdout is a terminal
		s.renderer.out = s.out
	}
	if opts.Interactive != nil {
		s.interactive = *opts.Interactive
	} else {
		f, ok := stdin.(*os.File)
		s.interactive = ok && isTerminal(f.Fd())
	}

	if prompt != nil {
		ok, stopped := s.turn(*prompt)
		// After a failed cleanup, a stuck turn may still be changing the player.
		if id := s.sessionID(); id != "" && !opts.JSON {
			if sig := s.say(stderr, fmt.Sprintf("session: %s  (continue with --resume %s)\n", id, id)); sig != nil {
				s.noteEnd(sig)
			}
		}
		select {
		case sig := <-s.interrupts: // at the very end of the turn
			s.noteEnd(sig)
		default:
		}
		switch {
		case s.unsafe:
			return exitTurnFailed
		case s.ended != nil:
			return interrupt.ExitCode(s.ended)
		case stopped:
			return exitInterrupted
		case ok:
			return exitOK
		}
		return exitTurnFailed
	}
	return s.loop(spec.DisplayName, cwd, permission)
}

type session struct {
	player      players.Player
	renderer    *Renderer // nil in JSON mode
	asJSON      bool
	out         io.Writer
	errOut      io.Writer
	lines       *lineReader
	interactive bool
	interrupts  <-chan os.Signal
	stopTimeout time.Duration
	unsafe      bool      // something the agent started may still be running
	ended       os.Signal // the signal that ends the program, if there was one
}

// noteEnd remembers a signal that ends the program. Ctrl+C only ends what is running.
func (s *session) noteEnd(sig os.Signal) {
	if sig != os.Interrupt {
		s.ended = sig
	}
}

// watchedOutput is stdout. Once nobody reads it any more (`chat | head`), that ends the program
// like a signal: the agent must not go on unseen.
type watchedOutput struct {
	io.Writer
	signals chan<- os.Signal
}

func (o *watchedOutput) Write(p []byte) (int, error) {
	n, err := o.Writer.Write(p)
	if errors.Is(err, syscall.EPIPE) {
		select {
		case o.signals <- syscall.SIGPIPE:
		default: // others are waiting already
		}
	}
	return n, err
}

// loop is the interactive conversation.
func (s *session) loop(name, cwd, permission string) int {
	if sig := s.say(s.out, fmt.Sprintf("%s in %s  [%s]  /exit to quit\n", name, cwd, permission)); sig != nil {
		return s.endAtPrompt(sig)
	}
	for {
		if sig := s.say(s.out, "\n> "); sig != nil {
			return s.endAtPrompt(sig)
		}
		var line string
		select {
		case l, ok := <-s.lines.next():
			if !ok {
				fmt.Fprintln(s.out)
				return exitOK
			}
			line = strings.TrimSpace(l)
		case sig := <-s.interrupts:
			return s.endAtPrompt(sig)
		}
		switch line {
		case "":
			continue
		case "/exit", "/quit":
			return exitOK
		case "/session":
			id := s.player.SessionID()
			if id == "" {
				id = "(none yet)"
			}
			if sig := s.say(s.out, id+"\n"); sig != nil {
				return s.endAtPrompt(sig)
			}
			continue
		}
		s.turn(line)
		if s.unsafe {
			return exitTurnFailed // another turn could clash with what is still running
		}
		if s.ended != nil {
			return interrupt.ExitCode(s.ended)
		}
	}
}

// say writes to stdout or stderr while no turn runs, and returns the signal that came meanwhile, if
// any: writing can wait for ever (a paused pager).
func (s *session) say(w io.Writer, text string) os.Signal {
	written := start(func() { fmt.Fprint(w, text) })
	select {
	case <-written:
		return nil
	case sig := <-s.interrupts:
		waitShortly(written)
		return sig
	}
}

// endAtPrompt ends the conversation because of sig and returns the exit code.
func (s *session) endAtPrompt(sig os.Signal) int {
	waitShortly(start(func() { fmt.Fprintln(s.out) }))
	if s.noteEnd(sig); s.ended != nil {
		return interrupt.ExitCode(s.ended)
	}
	return exitOK
}

// start runs write, which may block for ever, and closes the channel once it is done.
func start(write func()) <-chan struct{} {
	written := make(chan struct{})
	go func() {
		write()
		close(written)
	}()
	return written
}

// waitShortly doesn't wait long, in case writing is blocked.
func waitShortly(written <-chan struct{}) {
	select {
	case <-written:
	case <-time.After(time.Second):
	}
}

// sessionID is the session to resume, or "" if resuming is not safe.
func (s *session) sessionID() string {
	if s.unsafe {
		return ""
	}
	return s.player.SessionID()
}

// turn runs one turn. ok is false when an error event was seen; stopped is true after Ctrl+C or
// a signal that ends the program (see ended), which cancel the turn and kill the backend. If it
// cannot be confirmed that everything stopped, ok is false and s.unsafe is set.
func (s *session) turn(prompt string) (ok, stopped bool) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	ok = true
	var mu sync.Mutex     // one event at a time
	var ended atomic.Bool // a stuck turn must not write to the terminal later
	show := func(evt players.Event) bool {
		if ended.Load() {
			return false
		}
		mu.Lock()
		defer mu.Unlock()
		if ended.Load() {
			return false
		}
		if evt.Type == players.Error {
			ok = false
		}
		s.display(evt)
		return true
	}
	emit := func(evt players.Event) {
		if !show(evt) {
			return
		}
		if evt.Type == players.PermissionRequested {
			allow := !s.asJSON && s.askPermission(ctx)
			if err := s.player.AnswerPermission(evt.Str("request_id"), allow); err != nil {
				show(players.ErrorEvent(err.Error()))
			}
		}
	}
	done := make(chan error, 1)
	go func() { done <- s.player.Send(ctx, prompt, emit) }()
	select {
	case err := <-done:
		if err != nil && !errors.Is(err, context.Canceled) {
			ok = false
			s.display(players.ErrorEvent(err.Error()))
		}
		return s.checkCleanup(s.player.Cleanup()) && ok, false
	case sig := <-s.interrupts:
		s.noteEnd(sig)
		cancel()
		err := players.AwaitSend(ctx, done, s.stopTimeout)
		ended.Store(true)
		if errors.Is(err, players.ErrSendStuck) {
			// It may be stuck writing to stdout, so do not wait for mu or write there.
			s.unsafe = true
			s.warnStuck(err)
			return false, true
		}
		if s.checkCleanup(s.player.Cleanup()) && s.renderer != nil {
			s.renderer.stopped()
		}
		return false, true
	}
}

// checkCleanup reports whether the turn's processes stopped, and warns if that could
// not be confirmed.
func (s *session) checkCleanup(err error) bool {
	if err == nil {
		return true
	}
	s.unsafe = true
	s.display(players.ErrorEvent(cleanupWarning(err)))
	return false
}

func cleanupWarning(err error) string {
	return "Agent cleanup failed (" + err.Error() +
		"). Stop any leftover processes before you work in this folder again."
}

// warnStuck warns on stderr, without waiting long in case that is blocked too.
func (s *session) warnStuck(err error) {
	waitShortly(start(func() { fmt.Fprintln(s.errOut, "[FAILED] "+cleanupWarning(err)) }))
}

func (s *session) display(evt players.Event) {
	if s.asJSON {
		fmt.Fprintln(s.out, EventJSON(evt))
	} else if s.renderer != nil {
		s.renderer.Show(evt)
	}
}

// askPermission asks on the terminal. Non-interactive input always denies; only an
// explicit yes grants an action. A cancelled turn denies.
func (s *session) askPermission(ctx context.Context) bool {
	if !s.interactive || ctx.Err() != nil {
		return false
	}
	fmt.Fprint(s.out, "Allow this action? [y/N] ")
	select {
	case line, ok := <-s.lines.next():
		if !ok {
			return false
		}
		answer := strings.ToLower(strings.TrimSpace(line))
		// If the answer and a cancellation came together, the cancellation wins.
		return ctx.Err() == nil && (answer == "y" || answer == "yes")
	case <-ctx.Done():
		return false
	}
}

// EventJSON is one --json output line: Python's json.dumps(evt.to_dict(),
// ensure_ascii=False) with "type" first, then the data fields in sorted order.
func EventJSON(evt players.Event) string {
	keys := make([]string, 0, len(evt.Data))
	for k := range evt.Data {
		if k != "type" {
			keys = append(keys, k)
		}
	}
	sort.Strings(keys)
	var b strings.Builder
	b.WriteString(`{"type": ` + players.DumpsJSON(evt.Type))
	for _, k := range keys {
		b.WriteString(", " + players.DumpsJSON(k) + ": " + players.DumpsJSON(evt.Data[k]))
	}
	b.WriteString("}")
	return b.String()
}

// lineReader reads stdin lines on a goroutine so a prompt can also wait for Ctrl+C.
// It starts on first use, so a one-shot turn never reads stdin unless it must.
type lineReader struct {
	r     io.Reader
	ch    chan string
	stop  chan struct{}
	start sync.Once
	end   sync.Once
}

func newLineReader(r io.Reader) *lineReader {
	return &lineReader{r: r, ch: make(chan string), stop: make(chan struct{})}
}

// next returns the channel of lines; it is closed at end of input.
func (l *lineReader) next() <-chan string {
	l.start.Do(func() { go l.read() })
	return l.ch
}

func (l *lineReader) read() {
	defer close(l.ch)
	br := bufio.NewReader(l.r)
	for {
		s, err := br.ReadString('\n')
		if s != "" {
			s = strings.TrimSuffix(strings.TrimSuffix(s, "\n"), "\r")
			select {
			case l.ch <- s:
			case <-l.stop:
				return
			}
		}
		if err != nil {
			return
		}
	}
}

// close lets a reader blocked on delivering a line exit. A reader blocked inside Read
// stays until stdin closes, as with any blocking console read.
func (l *lineReader) close() { l.end.Do(func() { close(l.stop) }) }
