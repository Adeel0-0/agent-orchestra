// Command apptool runs the local app server with the real Go code, so the comparison
// suite can send the same HTTP requests to it and to the Rust server
// (crates/orchestra/examples/app_tool.rs). It is a test tool: it is never built into a
// release.
//
//	apptool <data-folder> ui|api [picker] [agents]
//
// It reads the launch token from the first line of stdin (a made-up test token, never
// a real one, and never a command argument), opens the store in <data-folder>, and
// serves on a random 127.0.0.1 port with the same server settings as `orchestra ui`
// (ReadHeaderTimeout, IdleTimeout, exclusive address on Windows). "ui" serves the
// embedded UI and the bootstrap exchange; "api" serves the API only. "picker" adds a
// native folder picker that answers with the fixed text "/picked/folder". Agents fail
// to start unless "agents" is given: then every session gets scriptedPlayer, a made-up
// agent that answers each prompt by its first word (see scriptedPlayer; the same in
// app_tool.rs). GET /api/players reports fixed, made-up players and a one-model
// catalog (fixedPlayers).
//
// It prints "ready <port>", then "nonce <n>" lines with four one-use bootstrap nonces,
// and serves until stdin closes. Each further stdin line is a command, answered with
// one line:
//
//	publish <session-id> <json-object>
//	    journals the event and sends it to the session's subscribers (Manager.Publish,
//	    no player), prints "published <seq>" or "error <text>"
//	flood <session-id> <count> <bytes>
//	    publishes <count> events {"type":"text.delta","text":"xx..."} with <bytes>
//	    letters each, as fast as it can, prints "flooded <last-seq>" or "error <text>"
//	journal <session-id>
//	    prints "journal " and the session's stored events (at most 1000), separated
//	    by tabs, or "error <text>"
//
// When stdin closes it stops the server as `orchestra ui` does (Runtime.Stop), which
// closes event streams with TryAgainLater. Errors go to stderr with exit code 1; wrong
// arguments exit with 2.
package main

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"

	"github.com/Adeel0-0/agent-orchestra/internal/app"
	"github.com/Adeel0-0/agent-orchestra/internal/players"
	"github.com/Adeel0-0/agent-orchestra/internal/webui"
)

// nonces is how many bootstrap nonces the tool prints.
const nonces = 4

func main() {
	// An empty folder would make OpenStore use the user's real data folder.
	valid := len(os.Args) >= 3 && os.Args[1] != "" && (os.Args[2] == "ui" || os.Args[2] == "api")
	picker, agents := false, false
	for i := 3; valid && i < len(os.Args); i++ {
		switch {
		case os.Args[i] == "picker" && !picker && !agents:
			picker = true
		case os.Args[i] == "agents" && !agents:
			agents = true
		default:
			valid = false
		}
	}
	if !valid {
		fmt.Fprintln(os.Stderr, "usage: apptool <data-folder> ui|api [picker] [agents]")
		os.Exit(2)
	}
	if err := run(os.Args[1], os.Args[2] == "ui", picker, agents); err != nil {
		fmt.Fprintln(os.Stderr, "error:", err)
		os.Exit(1)
	}
}

func run(data string, ui, picker, agents bool) error {
	stdin := bufio.NewReader(os.Stdin)
	token, err := stdin.ReadString('\n')
	if err != nil {
		return fmt.Errorf("read token: %w", err)
	}
	cfg := app.Config{
		Token: strings.TrimRight(token, "\r\n"),
		Factory: func(app.Session, string) (players.Player, error) {
			return nil, errors.New("apptool starts no agents")
		},
		KeyPresent:   func() bool { return false },
		PlayerHealth: func(context.Context) []app.PlayerHealth { return fixedPlayers() },
		Models: func(context.Context) ([]any, error) {
			return []any{map[string]any{"id": "vendor/model<1>", "name": "Model & co", "context_length": 128000.0}}, nil
		},
	}
	if ui {
		cfg.Web = webui.FS()
	}
	if agents {
		cfg.Factory = func(s app.Session, cwd string) (players.Player, error) { return newScripted(s, cwd), nil }
	}
	if picker {
		cfg.FolderPicker = func(context.Context) (string, error) { return "/picked/folder", nil }
	}
	rt, err := app.StartRuntime(app.LaunchConfig{DataDir: data, App: cfg})
	if err != nil {
		return err
	}
	fmt.Printf("ready %d\n", rt.Port)
	for i := 0; i < nonces; i++ {
		fmt.Printf("nonce %s\n", rt.App.Bootstrap.Issue(60e9))
	}
	err = commands(stdin, rt.App)
	if stopErr := rt.Stop(); err == nil {
		err = stopErr
	}
	return err
}

// fixedPlayers is the made-up player health GET /api/players reports (the same in
// app_tool.rs): one ready player, one missing with a fix that needs HTML escaping, and
// OpenRouter logged out with the catalog.
func fixedPlayers() []app.PlayerHealth {
	path, version, fix, no := "C:/bin/codex", "codex 1.0", "Install <claude> & log in", false
	return []app.PlayerHealth{
		{ID: "codex", Name: "Codex", Path: &path, Version: &version},
		{ID: "claude", Name: "Claude", Fix: &fix},
		{ID: "openrouter", Name: "OpenRouter", LoggedIn: &no},
	}
}

// commands answers stdin commands until stdin closes.
func commands(stdin *bufio.Reader, a *app.App) error {
	for {
		line, err := stdin.ReadString('\n')
		if line = strings.TrimRight(line, "\r\n"); line != "" {
			fmt.Println(command(a, line))
		}
		if err == io.EOF {
			return nil
		}
		if err != nil {
			return err
		}
	}
}

func command(a *app.App, line string) string {
	name, rest, _ := strings.Cut(line, " ")
	switch name {
	case "publish":
		sid, raw, _ := strings.Cut(rest, " ")
		var event map[string]any
		if err := json.Unmarshal([]byte(raw), &event); err != nil || event == nil {
			return "error the event must be a JSON object"
		}
		rec, err := a.Manager.Publish(sid, event)
		if err != nil {
			return "error " + err.Error()
		}
		return fmt.Sprintf("published %d", rec.Seq)
	case "flood":
		fields := strings.Fields(rest)
		if len(fields) != 3 {
			return "error usage: flood <session-id> <count> <bytes>"
		}
		count, err1 := strconv.Atoi(fields[1])
		size, err2 := strconv.Atoi(fields[2])
		if err1 != nil || err2 != nil || count < 1 || size < 0 {
			return "error usage: flood <session-id> <count> <bytes>"
		}
		text := strings.Repeat("x", size)
		var last int64
		for i := 0; i < count; i++ {
			rec, err := a.Manager.Publish(fields[0], map[string]any{"type": "text.delta", "text": text})
			if err != nil {
				return "error " + err.Error()
			}
			last = rec.Seq
		}
		return fmt.Sprintf("flooded %d", last)
	case "journal":
		records, err := a.Store.Events(rest, 0, 1000)
		if err != nil {
			return "error " + err.Error()
		}
		payloads := make([]string, len(records))
		for i, rec := range records {
			payloads[i] = rec.Payload
		}
		return "journal " + strings.Join(payloads, "\t")
	}
	return "error unknown command"
}

// scriptedPlayer is the made-up agent of "agents" mode (the same in app_tool.rs). It
// reads the prompt's first word:
//
//	echo <text>  sends <text> as a text.delta, then completes
//	ask          asks to run write_file (request "req-1") and waits for the answer or
//	             a cancel; then sends "allowed" or "denied" and completes
//	wait         waits until the turn is cancelled
//	fail         fails with "scripted failure"
//	silent       returns without any event
//
// Anything else just completes. It starts no processes.
//
// Runs (races and relays) write their own prompts, so there the session's model is the
// script: "script " and the turns, separated by "|" (the last one repeats), each a
// list of steps separated by ";":
//
//	say <text>           sends <text> as a text.delta, with "~" for a line break
//	flood <n> <text>     sends <text> n times, a text.delta each
//	write <path> <text>  writes <text> and a line break to a file in the folder
//	files <n>            writes n empty files, many/file-0000.txt and so on
//	big <n>              writes n lines "line <number>" to greeting.txt
//	ask                  as above, without completing
//	quota, error         ends the turn with an error event of kind "quota" or "other"
//	fail, wait           as above
//	stuck                makes Cleanup fail from now on
type scriptedPlayer struct {
	session string
	script  []string
	cwd     string
	stuck   atomic.Bool
	mu      sync.Mutex
	pending chan bool
}

func (p *scriptedPlayer) ID() string        { return "scripted" }
func (p *scriptedPlayer) SessionID() string { return "" }
func (p *scriptedPlayer) Cleanup() error {
	if p.stuck.Load() {
		return errors.New("scripted process still running")
	}
	return nil
}

func newScripted(s app.Session, cwd string) *scriptedPlayer {
	p := &scriptedPlayer{session: s.ID, cwd: cwd}
	if s.Model != nil {
		if script, ok := strings.CutPrefix(*s.Model, "script "); ok {
			p.script = strings.Split(script, "|")
		}
	}
	return p
}

func (p *scriptedPlayer) AnswerPermission(id string, allow bool) error {
	p.mu.Lock()
	answer := p.pending
	if id == "req-1" {
		p.pending = nil
	}
	p.mu.Unlock()
	if id != "req-1" || answer == nil {
		return errors.New("permission request is not pending")
	}
	answer <- allow
	return nil
}

func (p *scriptedPlayer) Send(ctx context.Context, prompt string, emit func(players.Event)) error {
	if p.script != nil {
		return p.follow(ctx, emit)
	}
	word, rest, _ := strings.Cut(prompt, " ")
	switch word {
	case "echo":
		emit(players.NewEvent(players.TextDelta, map[string]any{"text": rest}))
	case "ask":
		if err := p.ask(ctx, emit); err != nil {
			return err
		}
	case "wait":
		<-ctx.Done()
		return ctx.Err()
	case "fail":
		return errors.New("scripted failure")
	case "silent":
		return nil
	}
	emit(players.NewEvent(players.TurnCompleted, map[string]any{"stop_reason": "end_turn"}))
	return nil
}

// ask asks for a permission and waits for the answer or a cancel.
func (p *scriptedPlayer) ask(ctx context.Context, emit func(players.Event)) error {
	answer := make(chan bool, 1)
	p.mu.Lock()
	p.pending = answer
	p.mu.Unlock()
	emit(players.NewEvent(players.PermissionRequested, map[string]any{"request_id": "req-1",
		"tool": "write_file", "input": map[string]any{"path": "a.txt"}, "reason": "scripted"}))
	select {
	case allow := <-answer:
		text := "denied"
		if allow {
			text = "allowed"
		}
		emit(players.NewEvent(players.TextDelta, map[string]any{"text": text}))
		return nil
	case <-ctx.Done():
		return ctx.Err()
	}
}

// turns counts each session's scripted turns: every turn gets a new player.
var (
	turnsMu sync.Mutex
	turns   = map[string]int{}
)

// follow runs the script's next turn.
func (p *scriptedPlayer) follow(ctx context.Context, emit func(players.Event)) error {
	turnsMu.Lock()
	turn := turns[p.session]
	turns[p.session]++
	turnsMu.Unlock()
	steps := p.script[min(turn, len(p.script)-1)]
	say := func(text string) {
		emit(players.NewEvent(players.TextDelta, map[string]any{"text": strings.ReplaceAll(text, "~", "\n")}))
	}
	for _, step := range strings.Split(steps, ";") {
		word, rest, _ := strings.Cut(step, " ")
		first, second, _ := strings.Cut(rest, " ")
		count, _ := strconv.Atoi(first)
		var err error
		switch word {
		case "say":
			say(rest)
		case "flood":
			for i := 0; i < count; i++ {
				say(second)
			}
		case "write":
			err = p.write(first, second+"\n")
		case "files":
			for i := 0; i < count && err == nil; i++ {
				err = p.write(fmt.Sprintf("many/file-%04d.txt", i), "")
			}
		case "big":
			var text strings.Builder
			for i := 0; i < count; i++ {
				fmt.Fprintf(&text, "line %d\n", i)
			}
			err = p.write("greeting.txt", text.String())
		case "ask":
			err = p.ask(ctx, emit)
		case "quota", "error":
			kind := "other"
			if word == "quota" {
				kind = "quota"
			}
			emit(players.NewEvent(players.Error, map[string]any{"message": "scripted " + word, "kind": kind, "retryable": false}))
			emit(players.NewEvent(players.TurnCompleted, map[string]any{"stop_reason": "error"}))
			return nil
		case "fail":
			err = errors.New("scripted failure")
		case "wait":
			<-ctx.Done()
			err = ctx.Err()
		case "stuck":
			p.stuck.Store(true)
		}
		if err != nil {
			return err
		}
	}
	emit(players.NewEvent(players.TurnCompleted, map[string]any{"stop_reason": "end_turn"}))
	return nil
}

func (p *scriptedPlayer) write(name, text string) error {
	path := filepath.Join(p.cwd, name)
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		return err
	}
	return os.WriteFile(path, []byte(text), 0o600)
}
