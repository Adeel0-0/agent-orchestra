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
	result := os.NewFile(3, "result")
	if os.Getenv(promptHelperEnv) == "save" {
		useVault(t, &slowVault{memoryVault{stored: map[string]string{}}, result})
		fmt.Fprint(result, SaveKeyInteractive(os.Stdin, os.Stdout))
		result.Close()
		os.Exit(0)
	}
	line, err := readHiddenLine(os.Stdin, os.Stdout)
	if errors.Is(err, ErrCancelled) {
		fmt.Fprint(result, "cancelled")
	} else {
		fmt.Fprintf(result, "%q %v", line, err)
	}
	result.Close()
	os.Exit(0)
}

// slowVault is a keyring that takes its time: it says "asked " and saves after a while.
type slowVault struct {
	memoryVault
	asked io.Writer
}

func (v *slowVault) Set(service, account, value string) error {
	fmt.Fprint(v.asked, "asked ")
	time.Sleep(300 * time.Millisecond)
	return v.memoryVault.Set(service, account, value)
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
	// Not Fd(): that would make Close wait for the reader below.
	raw, err := p.user.SyscallConn()
	must(err)
	var n int
	must(raw.Control(func(fd uintptr) {
		if err = unix.IoctlSetPointerInt(int(fd), unix.TIOCSPTLCK, 0); err == nil {
			n, err = unix.IoctlGetInt(int(fd), unix.TIOCGPTN)
		}
	}))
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
	p.run("read", p.terminal)
	p.eventually("the prompt", func() bool { return strings.Contains(p.screen(), keyPrompt) })
}

// run starts the helper with its output to stdout.
func (p *prompt) run(mode string, stdout *os.File) {
	p.t.Helper()
	read, write, err := os.Pipe()
	if err != nil {
		p.t.Fatal(err)
	}
	defer write.Close()
	p.result = read
	p.t.Cleanup(func() { read.Close() })
	p.cmd = exec.Command(os.Args[0], "-test.run=^TestPromptHelper$")
	p.cmd.Env = append(os.Environ(), promptHelperEnv+"="+mode)
	p.cmd.Stdin, p.cmd.Stdout, p.cmd.Stderr, p.cmd.ExtraFiles = p.terminal, stdout, p.terminal, []*os.File{write}
	p.cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true, Setctty: true}
	if err := p.cmd.Start(); err != nil {
		p.t.Fatal(err)
	}
	timer := time.AfterFunc(20*time.Second, func() { p.cmd.Process.Kill() })
	p.t.Cleanup(func() { timer.Stop(); p.cmd.Process.Kill(); p.cmd.Wait() })
}

// typesHalf types a part of a key and lets the terminal take it in.
func (p *prompt) typesHalf(text string) {
	p.t.Helper()
	p.types(text)
	time.Sleep(100 * time.Millisecond)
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
	if left, err := unix.IoctlGetInt(p.fd, unix.TIOCINQ); err != nil || left != 0 {
		p.t.Errorf("%d bytes are left for the next program (%v)", left, err)
	}
	// The terminal doesn't count a line that has no end yet, so end it. The mark also comes
	// after everything else on the screen.
	p.types("=\n")
	p.eventually("the mark", func() bool { return strings.Contains(p.screen(), "=") })
	if left, err := unix.IoctlGetInt(p.fd, unix.TIOCINQ); err != nil || left != len("=\n") {
		p.t.Errorf("a part of a line is left for the next program: %d bytes (%v)", left, err)
	}
	if strings.Contains(p.screen(), "sk-") {
		p.t.Errorf("the screen shows the key: %q", p.screen())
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
			p.typesHalf("sk-half")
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

// `openrouter-key | tee log`: Ctrl+C ends tee too. Writing to it must not end the program
// before the terminal is back.
func TestAReaderThatIsGoneLeavesTheEchoOn(t *testing.T) {
	for name, early := range map[string]bool{"before the prompt": true, "after the prompt": false} {
		t.Run(name, func(t *testing.T) {
			p := newPrompt(t)
			reader, stdout, err := os.Pipe()
			if err != nil {
				t.Fatal(err)
			}
			if early {
				reader.Close()
			}
			p.run("read", stdout)
			stdout.Close()
			if !early {
				if _, err := io.ReadFull(reader, make([]byte, len(keyPrompt))); err != nil {
					t.Fatal(err)
				}
				reader.Close()
				p.cmd.Process.Signal(syscall.SIGINT)
			}
			p.ends("cancelled")
		})
	}
}

// A closed window or a lost connection must not save the part that was typed.
func TestAHangupDoesNotSaveAPartOfTheKey(t *testing.T) {
	for i := 0; i < 10; i++ { // the end of the input and the signal race
		p := newPrompt(t)
		p.start()
		p.typesHalf("sk-half\x04") // Ctrl+D hands over what was typed so far
		p.user.Close()
		// Nothing at all: a second hangup ended the program after it had cancelled.
		if got, _ := io.ReadAll(p.result); string(got) != "cancelled" && len(got) != 0 {
			t.Fatalf("the prompt returned %q", got)
		}
	}
}

// Ctrl+D twice ends a line without Enter, as before.
func TestCtrlDEndsTheLine(t *testing.T) {
	p := newPrompt(t)
	p.start()
	p.typesHalf("sk-typed\x04")
	p.types("\x04")
	p.ends(`"sk-typed" <nil>`)
}

// The echo is back while the keyring is asked, so a second paste is seen, but it must not
// reach the shell.
func TestAKeyPastedAgainWhileSavingIsDropped(t *testing.T) {
	p := newPrompt(t)
	p.run("save", p.terminal)
	p.eventually("the prompt", func() bool { return strings.Contains(p.screen(), keyPrompt) })
	p.types("sk-typed\n")
	if _, err := io.ReadFull(p.result, make([]byte, len("asked "))); err != nil {
		t.Fatal(err)
	}
	p.types("again\n")
	p.ends("<nil>")
}

// Ctrl+C in a pasted text: the terminal drops what came before it, so the line that still
// arrives is only the rest of the key.
func TestAPasteWithCtrlCSavesNothing(t *testing.T) {
	for i := 0; i < 20; i++ { // the line and the signal race
		for _, end := range []string{"\x03", "\x1a", "\x1c"} {
			p := newPrompt(t)
			p.start()
			p.types("sk-half" + end + "rest\n")
			if got, _ := io.ReadAll(p.result); string(got) != "cancelled" {
				t.Fatalf("after %q the prompt returned %q", end, got)
			}
		}
	}
}
