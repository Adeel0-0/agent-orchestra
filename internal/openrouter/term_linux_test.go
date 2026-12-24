package openrouter

import (
	"bytes"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"strings"
	"sync"
	"syscall"
	"testing"
	"time"

	"golang.org/x/sys/unix"
)

// These tests run the real prompt in a process of its own, on a terminal of its own. The
// keys are made up and nothing reaches the keyring.

const promptHelperEnv = "ORCHESTRA_TEST_PROMPT"

// TestPromptHelper is that process. What was typed goes to a pipe, not to the terminal.
func TestPromptHelper(t *testing.T) {
	if os.Getenv(promptHelperEnv) == "" {
		t.Skip("only as another test's process")
	}
	line, err := readHiddenLine(os.Stdin, os.Stdout)
	result := os.NewFile(3, "result")
	if errors.Is(err, ErrCancelled) {
		fmt.Fprint(result, "cancelled")
	} else {
		fmt.Fprintf(result, "%q %v", line, err)
	}
	result.Close()
	os.Exit(0)
}

type prompt struct {
	t              *testing.T
	user, terminal *os.File // what a user types and sees on, and the program's end
	fd             int      // of terminal
	before         unix.Termios
	cmd            *exec.Cmd
	result         *os.File
	mu             sync.Mutex
	seen           bytes.Buffer
}

func newPrompt(t *testing.T) *prompt {
	t.Helper()
	must := func(err error) {
		t.Helper()
		if err != nil {
			t.Fatal(err)
		}
	}
	p := &prompt{t: t}
	var err error
	p.user, err = os.OpenFile("/dev/ptmx", os.O_RDWR|unix.O_NOCTTY, 0)
	must(err)
	t.Cleanup(func() { p.user.Close() })
	must(unix.IoctlSetPointerInt(int(p.user.Fd()), unix.TIOCSPTLCK, 0))
	n, err := unix.IoctlGetInt(int(p.user.Fd()), unix.TIOCGPTN)
	must(err)
	p.terminal, err = os.OpenFile(fmt.Sprintf("/dev/pts/%d", n), os.O_RDWR|unix.O_NOCTTY, 0)
	must(err)
	t.Cleanup(func() { p.terminal.Close() })
	p.fd = int(p.terminal.Fd())
	before, err := unix.IoctlGetTermios(p.fd, unix.TCGETS)
	must(err)
	p.before = *before
	go func() {
		buf := make([]byte, 1024)
		for {
			n, err := p.user.Read(buf)
			p.mu.Lock()
			p.seen.Write(buf[:n])
			p.mu.Unlock()
			if err != nil {
				return
			}
		}
	}()
	return p
}

func (p *prompt) screen() string { p.mu.Lock(); defer p.mu.Unlock(); return p.seen.String() }

func (p *prompt) types(text string) {
	p.t.Helper()
	if _, err := p.user.WriteString(text); err != nil {
		p.t.Fatal(err)
	}
}

func (p *prompt) eventually(what string, done func() bool) {
	p.t.Helper()
	for until := time.Now().Add(10 * time.Second); !done(); time.Sleep(2 * time.Millisecond) {
		if time.Now().After(until) {
			p.t.Fatalf("timed out waiting for %s; the screen shows %q", what, p.screen())
		}
	}
}

// start runs the prompt and returns once it is shown.
func (p *prompt) start() {
	p.t.Helper()
	read, write, err := os.Pipe()
	if err != nil {
		p.t.Fatal(err)
	}
	defer write.Close()
	p.result = read
	p.t.Cleanup(func() { read.Close() })
	p.cmd = exec.Command(os.Args[0], "-test.run=^TestPromptHelper$")
	p.cmd.Env = append(os.Environ(), promptHelperEnv+"=1")
	p.cmd.Stdin, p.cmd.Stdout, p.cmd.Stderr, p.cmd.ExtraFiles = p.terminal, p.terminal, p.terminal, []*os.File{write}
	p.cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true, Setctty: true}
	if err := p.cmd.Start(); err != nil {
		p.t.Fatal(err)
	}
	timer := time.AfterFunc(20*time.Second, func() { p.cmd.Process.Kill() })
	p.t.Cleanup(func() { timer.Stop(); p.cmd.Process.Kill(); p.cmd.Wait() })
	p.eventually("the prompt", func() bool { return strings.Contains(p.screen(), keyPrompt) })
}

// ends waits for the end and checks what the prompt returned, that the terminal is as it was
// before, that nothing typed was shown, and that nothing is left for the next program.
func (p *prompt) ends(want string) {
	p.t.Helper()
	got, _ := io.ReadAll(p.result)
	p.cmd.Wait()
	if string(got) != want {
		p.t.Errorf("the prompt returned %q, want %q (%s)", got, want, p.cmd.ProcessState)
	}
	after, err := unix.IoctlGetTermios(p.fd, unix.TCGETS)
	if err != nil {
		p.t.Fatal(err)
	}
	if *after != p.before {
		p.t.Error("the terminal was not put back")
	}
	if strings.Contains(p.screen(), "sk-") {
		p.t.Errorf("the screen shows the key: %q", p.screen())
	}
	if left, err := unix.IoctlGetInt(p.fd, unix.TIOCINQ); err != nil || left != 0 {
		p.t.Errorf("%d bytes are left for the next program (%v)", left, err)
	}
}

func TestHiddenPromptReadsOneLine(t *testing.T) {
	p := newPrompt(t)
	p.start()
	p.types("sk-typed\n")
	p.ends(`"sk-typed" <nil>`)
}

// Ctrl+Z would hand the terminal to the shell, which shows what is typed again. After `fg`
// the key would be visible. It must not be ignored either: the terminal then drops what was
// typed so far, and the rest would be saved as the key.
func TestCtrlZCancelsTheHiddenPrompt(t *testing.T) {
	p := newPrompt(t)
	p.start()
	p.types("sk-half\x1a")
	p.ends("cancelled")
}

// A signal must not leave the terminal without echo.
func TestASignalCancelsTheHiddenPrompt(t *testing.T) {
	for _, sig := range []syscall.Signal{syscall.SIGINT, syscall.SIGTERM, syscall.SIGHUP, syscall.SIGQUIT, syscall.SIGTSTP} {
		t.Run(sig.String(), func(t *testing.T) {
			p := newPrompt(t)
			p.start()
			p.types("sk-half")
			p.cmd.Process.Signal(sig)
			p.ends("cancelled")
		})
	}
}

// SIGSTOP can't be caught. While the program is stopped, a shell shows what is typed again.
func TestAStoppedHiddenPromptIsCancelledWhenItGoesOn(t *testing.T) {
	p := newPrompt(t)
	p.start()
	p.cmd.Process.Signal(syscall.SIGSTOP)
	p.eventually("the stop", func() bool {
		data, _ := os.ReadFile(fmt.Sprintf("/proc/%d/stat", p.cmd.Process.Pid))
		return bytes.Contains(data, []byte(") T "))
	})
	if err := unix.IoctlSetTermios(p.fd, unix.TCSETS, &p.before); err != nil {
		t.Fatal(err)
	}
	p.cmd.Process.Signal(syscall.SIGCONT)
	p.ends("cancelled")
}

// The rest of a pasted text must not reach the shell, which would run and remember it.
func TestTheRestOfAPasteIsDropped(t *testing.T) {
	p := newPrompt(t)
	p.start()
	p.types("sk-first\nsk-second\nsk-third")
	p.ends(`"sk-first" <nil>`)
}

// What was typed before the prompt was shown on the screen, so it is not part of the key.
func TestWhatWasTypedBeforeThePromptIsDropped(t *testing.T) {
	p := newPrompt(t)
	p.types("early\nmore")
	p.eventually("the echo", func() bool { return strings.Contains(p.screen(), "more") })
	p.start()
	p.types("sk-typed\n")
	p.ends(`"sk-typed" <nil>`)
}
