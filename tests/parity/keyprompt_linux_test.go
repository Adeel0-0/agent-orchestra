package parity

import (
	"bytes"
	"fmt"
	"net"
	"os"
	"os/exec"
	"path/filepath"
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

// startWithoutWaiting starts cmd with its terminal (fd) in non-blocking mode, as another
// program can leave it. os/exec takes that mode away when it starts a program, so a shell
// starts first and becomes the program once the mode is set.
func startWithoutWaiting(t *testing.T, cmd *exec.Cmd, fd int) {
	t.Helper()
	wait, start, err := os.Pipe()
	if err != nil {
		t.Fatal(err)
	}
	defer wait.Close()
	defer start.Close()
	cmd.ExtraFiles = []*os.File{wait} // 3
	cmd.Args = []string{"sh", "-c", `read _ <&3; exec 3<&-; exec "$0" "$@"`, cmd.Path, cmd.Args[1]}
	cmd.Path = "/bin/sh"
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	if err := unix.SetNonblock(fd, true); err != nil {
		t.Fatal(err)
	}
	if _, err := start.WriteString("\n"); err != nil {
		t.Fatal(err)
	}
}

func TestKeyPromptMatches(t *testing.T) {
	ref, cand := program(t, referenceEnv), program(t, candidateEnv)
	const secret = "sk-or-v1-made-up"
	for name, c := range map[string]struct {
		types, want string
		wait        time.Duration
	}{
		"a terminal that doesn't wait": {secret + "\n", "Unable to save", 100 * time.Millisecond},
		"a key":                        {secret + "\n", "exit status 2\r\nUnable to save", 0},
		"an edited key":                {secret + " \x7f\n", "Unable to save", 0}, // with the space it is refused
		"only the first line":          {secret + "\nmore\n", "Unable to save", 0},
		"a key with a space":           {secret + " x\n", "no whitespace", 0},
		"nothing":                      {"\n", "no whitespace", 0},
		"bytes that aren't text":       {secret + "\xff\n", "Unable to save", 0},
		"Ctrl+C":                       {"\x03", "exit status 130", 0},
		"Ctrl+C after a key":           {secret + "\x03", "exit status 130", 0},
		"Ctrl+D":                       {"\x04", "exit status 130", 0},
		"Ctrl+D after a key":           {secret + "\x04\x04", "Unable to save", 0},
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
				if c.wait > 0 {
					startWithoutWaiting(t, cmd, int(terminal.Fd()))
				} else if err := cmd.Start(); err != nil {
					t.Fatal(err)
				}
				timer := time.AfterFunc(stepTimeout, func() { cmd.Process.Kill() })
				defer timer.Stop()
				for until := time.Now().Add(stepTimeout); !strings.Contains(screen(), "(hidden): "); time.Sleep(5 * time.Millisecond) {
					if time.Now().After(until) {
						t.Fatalf("no prompt: %q", screen())
					}
				}
				time.Sleep(c.wait)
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

// A keyring can wait for the user for ever. Ctrl+C must still end the command then. Go dies
// of the signal; Rust, which still catches it, exits with the code a shell shows for that.
func TestKeyCommandEndsWhileTheKeyringHangs(t *testing.T) {
	for _, path := range []string{program(t, referenceEnv), program(t, candidateEnv)} {
		root := emptyWorkspace(t)
		bus, err := net.Listen("unix", filepath.Join(t.TempDir(), "bus"))
		if err != nil {
			t.Fatal(err)
		}
		defer bus.Close()
		asked := make(chan net.Conn, 1)
		go func() {
			if conn, err := bus.Accept(); err == nil {
				asked <- conn // and never answered
			}
		}()
		user, terminal := openTerminal(t)
		shown := make(chan struct{})
		go func() {
			var seen []byte
			buf := make([]byte, 1024)
			for told := false; ; {
				n, err := user.Read(buf)
				if seen = append(seen, buf[:n]...); !told && bytes.Contains(seen, []byte("(hidden): ")) {
					close(shown)
					told = true
				}
				if err != nil {
					return
				}
			}
		}()
		cmd := exec.Command(path, "openrouter-key")
		cmd.Dir, cmd.Env = root, append(shutOut(root, root), "DBUS_SESSION_BUS_ADDRESS=unix:path="+bus.Addr().String())
		cmd.Stdin, cmd.Stdout, cmd.Stderr = terminal, terminal, terminal
		cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true, Setctty: true}
		if err := cmd.Start(); err != nil {
			t.Fatal(err)
		}
		timer := time.AfterFunc(stepTimeout, func() { cmd.Process.Kill() })
		select {
		case <-shown: // what is typed before the prompt is dropped
		case <-time.After(stepTimeout):
			t.Errorf("%s showed no prompt", path)
		}
		user.WriteString("sk-or-v1-made-up\n")
		select {
		case conn := <-asked:
			defer conn.Close()
		case <-time.After(stepTimeout):
			t.Errorf("%s never asked the keyring", path)
		}
		user.WriteString("\x03")
		cmd.Wait()
		timer.Stop()
		if got := cmd.ProcessState.String(); got != "signal: interrupt" && got != "exit status 130" {
			t.Errorf("%s: %s", path, got)
		}
	}
}
