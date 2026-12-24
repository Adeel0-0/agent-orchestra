package parity

import (
	"bytes"
	"fmt"
	"os"
	"os/exec"
	"strings"
	"sync"
	"syscall"
	"testing"
	"time"

	"golang.org/x/sys/unix"
)

// These tests run the real `openrouter-key` command of both programs on a terminal of their
// own. The keyring is shut out (see shutOut), so no key is ever saved, and the keys are made
// up. Only on Linux: elsewhere the command could change the user's real key.

// openTerminal makes a new terminal: what a user sees and types on, and the program's end.
func openTerminal(t *testing.T) (user, program *os.File) {
	t.Helper()
	user, err := os.OpenFile("/dev/ptmx", os.O_RDWR|unix.O_NOCTTY, 0)
	if err != nil {
		t.Fatalf("no terminals here: %v", err)
	}
	t.Cleanup(func() { user.Close() })
	fd := int(user.Fd())
	if err := unix.IoctlSetPointerInt(fd, unix.TIOCSPTLCK, 0); err != nil {
		t.Fatal(err)
	}
	n, err := unix.IoctlGetInt(fd, unix.TIOCGPTN)
	if err != nil {
		t.Fatal(err)
	}
	program, err = os.OpenFile(fmt.Sprintf("/dev/pts/%d", n), os.O_RDWR|unix.O_NOCTTY, 0)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { program.Close() })
	return user, program
}

func TestKeyPromptMatches(t *testing.T) {
	ref, cand := program(t, referenceEnv), program(t, candidateEnv)
	const secret = "sk-or-v1-made-up"
	for name, c := range map[string]struct{ types, want string }{
		"a key":                  {secret + "\n", "exit status 2\r\nUnable to save"},
		"an edited key":          {"x" + "\x7f" + secret + "\n", "Unable to save"},
		"only the first line":    {secret + "\nmore\n", "Unable to save"},
		"a key with a space":     {secret + " x\n", "no whitespace"},
		"nothing":                {"\n", "no whitespace"},
		"bytes that aren't text": {secret + "\xff\n", "Unable to save"},
		"Ctrl+C":                 {"\x03", "exit status 130"},
		"Ctrl+C after a key":     {secret + "\x03", "exit status 130"},
		"Ctrl+D":                 {"\x04", "exit status 130"},
		"Ctrl+D after a key":     {secret + "\x04\x04", "Unable to save"},
	} {
		t.Run(name, func(t *testing.T) {
			shows := func(path string) string {
				root := emptyWorkspace(t)
				user, terminal := openTerminal(t)
				before, err := unix.IoctlGetTermios(int(terminal.Fd()), unix.TCGETS)
				if err != nil {
					t.Fatal(err)
				}
				var mu sync.Mutex
				var seen bytes.Buffer
				closed := make(chan struct{})
				go func() {
					defer close(closed)
					buf := make([]byte, 1024)
					for {
						n, err := user.Read(buf)
						mu.Lock()
						seen.Write(buf[:n])
						mu.Unlock()
						if err != nil {
							return
						}
					}
				}()
				screen := func() string { mu.Lock(); defer mu.Unlock(); return seen.String() }

				cmd := exec.Command(path, "openrouter-key")
				cmd.Dir, cmd.Env = root, shutOut(root, root)
				cmd.Stdin, cmd.Stdout, cmd.Stderr = terminal, terminal, terminal
				cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true, Setctty: true}
				if err := cmd.Start(); err != nil {
					t.Fatal(err)
				}
				timer := time.AfterFunc(stepTimeout, func() { cmd.Process.Kill() })
				defer timer.Stop()
				for until := time.Now().Add(stepTimeout); !strings.Contains(screen(), "(hidden): "); time.Sleep(5 * time.Millisecond) {
					if time.Now().After(until) {
						t.Fatalf("no prompt: %q", screen())
					}
				}
				if _, err := user.WriteString(c.types); err != nil {
					t.Fatal(err)
				}
				cmd.Wait()
				after, err := unix.IoctlGetTermios(int(terminal.Fd()), unix.TCGETS)
				if err != nil {
					t.Fatal(err)
				}
				terminal.Close() // the reader above ends once all was read
				<-closed
				if text := screen(); strings.Contains(text, "made-up") || strings.Contains(text, "sk-") {
					t.Errorf("%s shows the key: %q", path, text)
				}
				return fmt.Sprintf("%s\r\n%s\nterminal as before: %v", cmd.ProcessState,
					strings.TrimPrefix(screen(), "OpenRouter API key (hidden): \r\n"), *after == *before)
			}
			want, got := shows(ref), shows(cand)
			if !strings.Contains(want, c.want) || !strings.Contains(want, "terminal as before: true") {
				t.Fatalf("the reference's result: %q", want)
			}
			if got != want {
				t.Errorf("%q\nreference:\n%q", got, want)
			}
		})
	}
}
