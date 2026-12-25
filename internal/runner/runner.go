// Package runner executes pipeline commands with a timeout that kills the whole
// process tree (orchestra/runner.py). Each command runs in its own process group
// (a Job Object on Windows), so `cmd.exe -> npm -> node` dies together.
package runner

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/proctree"
)

const (
	// DefaultTimeout matches Python's timeout_seconds=300.
	DefaultTimeout = 300 * time.Second
	// pipeGrace bounds the wait for output pipes after a kill (Python waits 5s).
	pipeGrace = 5 * time.Second
	// payloadTailBytes keeps event payloads small; Python stores whole outputs.
	payloadTailBytes = 64 * 1024
)

// Command is either a shell string (Shell) or a direct argument list (Args).
type Command struct {
	Shell string
	Args  []string
}

// ShellCommand runs s through cmd.exe /c on Windows and /bin/sh -c elsewhere.
func ShellCommand(s string) Command { return Command{Shell: s} }

// ArgsCommand runs args[0] directly with no shell.
func ArgsCommand(args ...string) Command { return Command{Args: args} }

func (c Command) display() string {
	if c.Args != nil {
		return strings.Join(c.Args, " ")
	}
	return c.Shell
}

// Options control one run. A zero Timeout means DefaultTimeout.
type Options struct {
	Cwd     string
	Env     map[string]string
	Timeout time.Duration
	// Ctx stops the command, and everything it started, when it is cancelled; nil means never.
	Ctx context.Context
}

// Result mirrors Python's ExecutionResult.
type Result struct {
	Command         string
	ExitCode        int
	Stdout          string
	Stderr          string
	DurationSeconds float64
	Success         bool
	ParsedJSON      map[string]any
	// Cleanup is set when it could not be confirmed that the command and everything it
	// started have stopped. Success is then false whatever the exit code.
	Cleanup error
}

// Payload is the event form of the result (to_dict), with stdout and stderr cut
// to their last 64 KB so a noisy command cannot bloat events.jsonl.
func (r Result) Payload() map[string]any {
	var parsed any
	if r.ParsedJSON != nil {
		parsed = r.ParsedJSON
	}
	return map[string]any{
		"command":          r.Command,
		"exit_code":        r.ExitCode,
		"stdout":           tail(r.Stdout, payloadTailBytes),
		"stderr":           tail(r.Stderr, payloadTailBytes),
		"duration_seconds": r.DurationSeconds,
		"success":          r.Success,
		"parsed_json":      parsed,
	}
}

// tail returns the last max bytes of s without splitting a UTF-8 character.
func tail(s string, max int) string {
	if len(s) <= max {
		return s
	}
	cut := len(s) - max
	for cut < len(s) && (s[cut]&0xC0) == 0x80 {
		cut++
	}
	return s[cut:]
}

// Runner runs commands in DefaultCwd unless Options.Cwd says otherwise.
type Runner struct {
	DefaultCwd string

	// confirm replaces processGroup.confirmStopped in tests; nil otherwise.
	confirm func(*processGroup, time.Duration) error
}

// New returns a runner rooted at cwd (the current directory if empty).
func New(cwd string) *Runner {
	if cwd == "" {
		cwd, _ = os.Getwd()
	}
	abs, err := filepath.Abs(cwd)
	if err != nil {
		abs = cwd
	}
	return &Runner{DefaultCwd: abs}
}

// lockedBuffer is written by exec's copy goroutine and read after Wait; after a
// WaitDelay expiry the goroutine may still be finishing, so access is locked.
type lockedBuffer struct {
	mu  sync.Mutex
	buf bytes.Buffer
}

func (b *lockedBuffer) Write(p []byte) (int, error) {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.buf.Write(p)
}

func (b *lockedBuffer) String() string {
	b.mu.Lock()
	defer b.mu.Unlock()
	return strings.ToValidUTF8(b.buf.String(), "�")
}

// Run executes cmd and never returns an error: failures are in the Result,
// as in Python (exit_code -1 and the reason in stderr). Afterwards it ends anything the
// command left running and confirms that the whole tree stopped; if that cannot be
// confirmed, Result.Cleanup is set and Success is false.
func (r *Runner) Run(c Command, opts Options) (res Result) {
	timeout := opts.Timeout
	if timeout <= 0 {
		timeout = DefaultTimeout
	}
	cwd := opts.Cwd
	if cwd == "" {
		cwd = r.DefaultCwd
	}
	res = Result{Command: c.display(), ExitCode: -1}
	start := time.Now()
	defer func() {
		res.DurationSeconds = math.Round(time.Since(start).Seconds()*1000) / 1000
		res.ParsedJSON = ExtractJSON(res.Stdout)
	}()

	parent := opts.Ctx
	if parent == nil {
		parent = context.Background()
	}
	ctx, cancel := context.WithTimeout(parent, timeout)
	defer cancel()

	cmd, err := buildCommand(ctx, c)
	if err != nil {
		res.Stderr = err.Error()
		return res
	}
	// Same guard as StartStream, on the program as found (cmd.Path) and its name, so a
	// git.cmd on PATH or a .bat script cannot have its path or arguments reinterpreted
	// by cmd.exe.
	if c.Args != nil && cmd.Err == nil && runtime.GOOS == "windows" {
		if err := CheckShimCommand(cmd); err != nil {
			res.Stderr = err.Error()
			return res
		}
	}
	cmd.Dir = cwd
	cmd.Env = mergeEnv(opts.Env)
	stdout, stderr := &lockedBuffer{}, &lockedBuffer{}
	cmd.Stdout, cmd.Stderr = stdout, stderr

	group, err := newProcessGroup(cmd)
	if err != nil {
		res.Stderr = err.Error()
		return res
	}
	defer group.close()
	// A stop that comes while the command is being started waits until its group is known.
	grouped := make(chan struct{})
	cmd.Cancel = func() error { <-grouped; return group.kill() }
	cmd.WaitDelay = pipeGrace

	if err := cmd.Start(); err != nil {
		res.Stderr = err.Error()
		return res
	}
	// Whatever happens below, the command's tree must be confirmed stopped. This runs
	// before group.close, which needs the job to still be open.
	defer func() {
		if cleanupErr := r.confirmStopped(group); cleanupErr != nil {
			res.Cleanup = errors.Join(res.Cleanup, cleanupErr)
		}
		if res.Cleanup != nil {
			res.Success = false
			res.Stderr = strings.TrimSpace(res.Stderr + "\n[cleanup] " + res.Cleanup.Error())
		}
	}()
	err = group.started(cmd.Process.Pid, false)
	close(grouped)
	if err != nil {
		res.Cleanup = proctree.Reap(cmd.Wait, pipeGrace+proctree.Timeout)
		res.Stderr = err.Error()
		return res
	}

	waitErr, waited := waitBounded(ctx, cmd.Wait, pipeGrace+proctree.Timeout)
	if !waited {
		// The command outlived its kill: its exit status (and its output, which it may
		// still be writing) cannot be trusted.
		res.Cleanup = waitErr
		res.Stderr = "Command did not exit after it was stopped."
		return res
	}
	res.Stdout = stdout.String()
	if errors.Is(ctx.Err(), context.DeadlineExceeded) {
		res.Stderr = fmt.Sprintf("Command timed out after %s seconds.", formatSeconds(timeout))
		return res
	}
	if ctx.Err() != nil {
		res.Stderr = "Command was stopped."
		return res
	}
	res.Stderr = stderr.String()
	if cmd.ProcessState != nil {
		res.ExitCode = cmd.ProcessState.ExitCode()
	} else if waitErr != nil {
		res.Stderr = waitErr.Error()
	}
	res.Success = res.ExitCode == 0
	return res
}

func (r *Runner) confirmStopped(g *processGroup) error {
	if r.confirm != nil {
		return r.confirm(g, proctree.Timeout)
	}
	return g.confirmStopped(proctree.Timeout)
}

// waitBounded runs wait until it returns. Once ctx is done (the command timed out and
// was killed), it waits at most limit more; ok is false if wait never returned, and
// err then wraps proctree.ErrUnconfirmed.
func waitBounded(ctx context.Context, wait func() error, limit time.Duration) (err error, ok bool) {
	done := make(chan error, 1)
	go func() { done <- wait() }()
	select {
	case err := <-done:
		return err, true
	case <-ctx.Done():
	}
	timer := time.NewTimer(limit)
	defer timer.Stop()
	select {
	case err := <-done:
		return err, true
	case <-timer.C:
		return fmt.Errorf("%w: the command did not exit within %s of being stopped", proctree.ErrUnconfirmed, limit), false
	}
}

func formatSeconds(d time.Duration) string {
	return strconv.FormatFloat(d.Seconds(), 'f', -1, 64)
}

func mergeEnv(extra map[string]string) []string {
	env := os.Environ()
	for k, v := range extra {
		env = append(env, k+"="+v)
	}
	return env
}

// ExtractJSON returns stdout as an object if the whole of it parses, otherwise
// the last line that is a JSON object (Python's _extract_json).
func ExtractJSON(text string) map[string]any {
	stripped := strings.TrimSpace(text)
	if stripped == "" {
		return nil
	}
	if obj, ok := parseObject(stripped); ok {
		return obj
	}
	lines := strings.Split(strings.ReplaceAll(stripped, "\r\n", "\n"), "\n")
	for i := len(lines) - 1; i >= 0; i-- {
		line := strings.TrimSpace(lines[i])
		if strings.HasPrefix(line, "{") && strings.HasSuffix(line, "}") {
			if obj, ok := parseObject(line); ok {
				return obj
			}
		}
	}
	return nil
}

func parseObject(s string) (map[string]any, bool) {
	var v any
	if err := json.Unmarshal([]byte(s), &v); err != nil {
		return nil, false
	}
	obj, ok := v.(map[string]any)
	return obj, ok
}

// RunScript runs a script the way `orchestra run` does: .py files with the
// Python found on PATH (python, python3, then the Windows "py -3" launcher),
// anything else directly.
func (r *Runner) RunScript(script string, args []string, opts Options) Result {
	path := script
	if !filepath.IsAbs(path) {
		base := opts.Cwd
		if base == "" {
			base = r.DefaultCwd
		}
		path = filepath.Join(base, path)
	}
	argv := append([]string{path}, args...)
	if strings.EqualFold(filepath.Ext(path), ".py") {
		interpreter, err := findPython()
		if err != nil {
			return Result{Command: strings.Join(argv, " "), ExitCode: -1, Stderr: err.Error()}
		}
		argv = append(interpreter, argv...)
	}
	return r.Run(ArgsCommand(argv...), opts)
}

func findPython() ([]string, error) {
	for _, name := range []string{"python", "python3"} {
		if p, err := exec.LookPath(name); err == nil {
			return []string{p}, nil
		}
	}
	if p, err := exec.LookPath("py"); err == nil {
		return []string{p, "-3"}, nil
	}
	return nil, errors.New("no Python interpreter found on PATH (tried python, python3, py)")
}
