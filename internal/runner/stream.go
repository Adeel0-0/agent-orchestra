package runner

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/proctree"
)

// cmdUnsafe are characters cmd.exe treats as syntax. npm installs CLIs as .cmd
// shims that Windows runs through cmd.exe, so arguments to a shim must not
// contain them; text like prompts goes on stdin instead (orchestra/players/process.py).
const cmdUnsafe = "&|<>^%\"!\r\n"

// maxLine bounds one line of CLI output; a single JSON event can carry a large tool output.
const maxLine = 16 * 1024 * 1024

// ErrUnsafeShimArgument is returned when an argument to a .cmd/.bat file would be reinterpreted.
var ErrUnsafeShimArgument = errors.New("argument would be interpreted by cmd.exe")

// ErrUnsafeShimPath is returned when the path of a .cmd/.bat file itself would be reinterpreted.
var ErrUnsafeShimPath = errors.New("its path would be interpreted by cmd.exe")

// StreamOptions configure a streaming process.
type StreamOptions struct {
	Cwd   string
	Env   map[string]string
	Stdin *string // written then closed; nil means no stdin
	// Interactive keeps stdin open for WriteLine (a JSON-RPC conversation such as
	// `codex app-server`). It cannot be combined with Stdin.
	Interactive bool
}

// Process is a running command whose stdout is read line by line as it is printed.
// It runs in its own process group (a Job Object on Windows), so Kill ends the tree.
//
// Always finish with Wait or Kill. If Kill cannot confirm that the tree stopped, the
// process is abandoned: Lines, Wait, WriteLine and CloseStdin return instead of
// waiting for a process that may never end.
type Process struct {
	cmd    *exec.Cmd
	group  *processGroup
	stdout io.ReadCloser
	stderr *lockedBuffer

	stdinMu sync.Mutex     // one writer at a time, so lines never interleave
	stdin   io.WriteCloser // nil unless Interactive or after CloseStdin

	reapOnce  sync.Once
	reaped    chan struct{} // closed once the main process was reaped; exitCode is then set
	exitCode  int
	killOnce  sync.Once
	killErr   error
	abandoned chan struct{} // closed when Kill could not confirm that the tree stopped

	stopTimeout time.Duration // limit for confirming that the tree stopped
	reapTimeout time.Duration // limit for then reaping the main process and its pipes
	// confirm replaces processGroup.confirmStopped in tests; nil otherwise.
	confirm func(*processGroup, time.Duration) error
}

// Resolve returns the full path of an executable on PATH, or "" if not found.
func Resolve(name string) string {
	p, err := exec.LookPath(name)
	if err != nil {
		return ""
	}
	return p
}

// openedName is path as Windows opens it: Windows drops trailing spaces, dots and "."
// segments, so "tool.cmd ", "tool.cmd." and "tool.cmd/." all run tool.cmd through
// cmd.exe. Cleaning and trimming repeat until nothing changes, because each can
// uncover more of the other ("tool.cmd ./.").
func openedName(path string) string {
	for {
		next := strings.TrimRight(filepath.Clean(path), " .")
		if next == path {
			return path
		}
		path = next
	}
}

// CheckShimArguments refuses a command cmd.exe would reinterpret when exe, the resolved
// program, is opened as a .cmd or .bat file. Windows runs those through cmd.exe, and
// Go's argument quoting is not safe for it. The path itself is on the command line
// cmd.exe parses, so a path with cmd.exe syntax in it is refused (ErrUnsafeShimPath),
// then the first unsafe argument (ErrUnsafeShimArgument). The argument error names the
// file that is opened.
func CheckShimArguments(exe string, args []string) error {
	return checkShim(exe, nil, args)
}

// CheckShimCommand is CheckShimArguments for a command exec has resolved: it checks
// cmd.Path and also cmd.Args[0], which is what goes on the command line when it differs
// (such as "git" for C:\...\git.cmd).
func CheckShimCommand(cmd *exec.Cmd) error {
	if len(cmd.Args) == 0 {
		return checkShim(cmd.Path, nil, nil)
	}
	return checkShim(cmd.Path, cmd.Args[:1], cmd.Args[1:])
}

func checkShim(exe string, names, args []string) error {
	opened := openedName(exe)
	if ext := strings.ToLower(filepath.Ext(opened)); ext != ".cmd" && ext != ".bat" {
		return nil
	}
	for _, name := range append([]string{exe}, names...) {
		if strings.ContainsAny(name, cmdUnsafe) {
			return fmt.Errorf("refusing to run %q: %w", name, ErrUnsafeShimPath)
		}
	}
	for _, arg := range args {
		if strings.ContainsAny(arg, cmdUnsafe) {
			return fmt.Errorf("refusing to pass %q to %s: %w; send text like this on stdin instead",
				arg, filepath.Base(opened), ErrUnsafeShimArgument)
		}
	}
	return nil
}

// StartStream starts argv with stdout piped for line reading and stderr collected.
func StartStream(argv []string, opts StreamOptions) (*Process, error) {
	if len(argv) == 0 {
		return nil, errors.New("empty command")
	}
	exe := Resolve(argv[0])
	if exe == "" {
		return nil, fmt.Errorf("command not found: %s", argv[0])
	}
	if err := CheckShimArguments(exe, argv[1:]); err != nil {
		return nil, err
	}
	cmd, err := buildCommand(context.Background(), ArgsCommand(append([]string{exe}, argv[1:]...)...))
	if err != nil {
		return nil, err
	}
	cmd.Dir = opts.Cwd
	cmd.Env = mergeEnv(opts.Env)
	if opts.Stdin != nil && opts.Interactive {
		return nil, errors.New("Stdin and Interactive cannot be combined")
	}
	if opts.Stdin != nil {
		cmd.Stdin = strings.NewReader(*opts.Stdin)
	}
	var stdin io.WriteCloser
	if opts.Interactive {
		if stdin, err = cmd.StdinPipe(); err != nil {
			return nil, err
		}
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		if stdin != nil {
			stdin.Close()
		}
		return nil, err
	}
	stderr := &lockedBuffer{}
	cmd.Stderr = stderr
	cmd.WaitDelay = pipeGrace

	group, err := newProcessGroup(cmd)
	if err != nil {
		return nil, err
	}
	if err := cmd.Start(); err != nil {
		group.close()
		return nil, err
	}
	if err := group.started(cmd.Process.Pid, true); err != nil {
		if errors.Is(err, ErrNoJobObject) {
			// Still suspended: it has run nothing and started nothing, so ending it
			// and collecting its exit is enough.
			killErr := cmd.Process.Kill()
			reapErr := proctree.Reap(cmd.Wait, pipeGrace+proctree.Timeout)
			group.close()
			if reapErr != nil {
				return nil, errors.Join(err, killErr, reapErr)
			}
			return nil, err
		}
		reapErr := proctree.Reap(cmd.Wait, pipeGrace+proctree.Timeout)
		stopErr := group.confirmStopped(proctree.Timeout) // it may have run before the error
		group.close()
		return nil, errors.Join(err, reapErr, stopErr)
	}
	return &Process{cmd: cmd, group: group, stdout: stdout, stderr: stderr, stdin: stdin,
		reaped: make(chan struct{}), exitCode: -1, abandoned: make(chan struct{}),
		stopTimeout: proctree.Timeout, reapTimeout: pipeGrace + proctree.Timeout}, nil
}

// ErrNoJobObject is returned by StartStream on Windows when Windows would not put the
// agent in a Job Object, for example because another job on the computer forbids it.
// The agent is stopped before it runs: without the job, what it started could not be
// stopped or checked later.
var ErrNoJobObject = errors.New("Windows did not let Orchestra put the agent in a Job Object " +
	"(another job on this computer may prevent it), so the agent was not started: " +
	"the processes it starts could not be stopped or checked")

// ErrStdinClosed is returned by WriteLine when stdin is not open for writing.
var ErrStdinClosed = errors.New("process stdin is closed")

// WriteLine writes data and a newline to an Interactive process's stdin.
func (p *Process) WriteLine(data []byte) error {
	line := append(append([]byte(nil), data...), '\n')
	return p.unlessAbandoned(func() error {
		p.stdinMu.Lock()
		defer p.stdinMu.Unlock()
		if p.stdin == nil {
			return ErrStdinClosed
		}
		_, err := p.stdin.Write(line)
		return err
	})
}

// CloseStdin closes an Interactive process's stdin; later WriteLine calls fail.
func (p *Process) CloseStdin() {
	_ = p.unlessAbandoned(func() error {
		p.stdinMu.Lock()
		defer p.stdinMu.Unlock()
		if p.stdin != nil {
			p.stdin.Close()
			p.stdin = nil
		}
		return nil
	})
}

// unlessAbandoned runs a stdin operation, which can block while the process does not
// read, and stops waiting for it if the process is abandoned.
func (p *Process) unlessAbandoned(op func() error) error {
	done := make(chan error, 1)
	go func() { done <- op() }()
	select {
	case err := <-done:
		return err
	case <-p.abandoned:
		return proctree.ErrUnconfirmed
	}
}

// Lines calls fn (on the caller's goroutine) for every non-empty stdout line, without
// its line ending, until stdout closes, fn returns false or the process is abandoned.
// Call it once: it may read past the last line it delivers.
func (p *Process) Lines(fn func(line string) bool) error {
	lines := make(chan string)
	finished := make(chan error, 1)
	stop := make(chan struct{})
	defer close(stop)
	go func() { finished <- p.scan(lines, stop) }()
	for {
		select {
		case line := <-lines:
			if !fn(line) {
				return nil
			}
		case err := <-finished:
			return err
		case <-p.abandoned:
			return proctree.ErrUnconfirmed
		}
	}
}

// scan sends stdout's non-empty lines until it ends or stop is closed. lines has no
// buffer, so every line has been received by the time scan returns.
func (p *Process) scan(lines chan<- string, stop <-chan struct{}) error {
	sc := bufio.NewScanner(p.stdout)
	sc.Buffer(make([]byte, 64*1024), maxLine)
	for sc.Scan() {
		line := strings.TrimRight(strings.ToValidUTF8(sc.Text(), "�"), "\r")
		if line == "" {
			continue
		}
		select {
		case lines <- line:
		case <-stop:
			return nil
		}
	}
	if err := sc.Err(); err != nil && !errors.Is(err, os.ErrClosed) {
		return err
	}
	return nil
}

// reap starts collecting the main process's exit status in the background, once.
func (p *Process) reap() {
	p.reapOnce.Do(func() {
		go func() {
			_ = p.cmd.Wait()
			if p.cmd.ProcessState != nil {
				p.exitCode = p.cmd.ProcessState.ExitCode()
			}
			close(p.reaped)
		}()
	})
}

func (p *Process) exited() bool {
	select {
	case <-p.reaped:
		return true
	default:
		return false
	}
}

// Wait waits for exit, ends anything the command left running and returns the exit
// code (-1 if it never ran normally or was abandoned). Kill then reports whether
// everything stopped.
func (p *Process) Wait() int {
	p.reap()
	select {
	case <-p.reaped:
		_ = p.Kill() // the result is kept for the caller's own Kill
	case <-p.abandoned:
	}
	if !p.exited() {
		return -1
	}
	return p.exitCode
}

// Stderr returns everything the process wrote to stderr so far.
func (p *Process) Stderr() string { return p.stderr.String() }

// Pid is the process id of the started command.
func (p *Process) Pid() int { return p.cmd.Process.Pid }

// Kill ends the process and everything it started (including processes it left
// running after exiting, such as `npm run dev &`), then reaps it. It returns nil only
// when all of that is confirmed, and otherwise an error wrapping
// proctree.ErrUnconfirmed, within a time limit. Safe to call more than once (the first
// result is kept), concurrently with Wait, and after the process has exited.
func (p *Process) Kill() error {
	p.killOnce.Do(func() {
		p.killErr = proctree.ErrUnconfirmed // stays if stop panics
		defer func() {
			if p.killErr != nil {
				close(p.abandoned)
			}
		}()
		p.killErr = p.stop()
	})
	return p.killErr
}

func (p *Process) stop() error {
	if !p.exited() {
		_ = p.group.kill() // confirmStopped decides whether this worked
	}
	p.reap() // an unreaped main process would keep its group alive
	confirm := (*processGroup).confirmStopped
	if p.confirm != nil {
		confirm = p.confirm
	}
	err := confirm(p.group, p.stopTimeout)
	reapErr := proctree.WaitExit(p.reaped, p.reapTimeout)
	p.group.close() // Windows: KILL_ON_JOB_CLOSE is one more attempt if that failed
	return errors.Join(err, reapErr)
}
