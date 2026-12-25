package parity

import (
	"bytes"
	"fmt"
	"io"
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

// watch reads the user's screen until the terminal is closed.
func watch(user *os.File) (screen func() string, closed <-chan struct{}) {
	var mu sync.Mutex
	var seen bytes.Buffer
	ended := make(chan struct{})
	go func() {
		defer close(ended)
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
	return func() string { mu.Lock(); defer mu.Unlock(); return seen.String() }, ended
}

// inputLeft says what a shell would read next. The terminal doesn't count a line without its
// end, so this ends it.
func inputLeft(t *testing.T, user, terminal *os.File, screen func() string) string {
	t.Helper()
	if _, err := user.WriteString("=\n"); err != nil {
		t.Fatal(err)
	}
	for until := time.Now().Add(stepTimeout); !strings.Contains(screen(), "="); time.Sleep(2 * time.Millisecond) {
		if time.Now().After(until) {
			t.Fatalf("the terminal shows nothing any more: %q", screen())
		}
	}
	n, err := unix.IoctlGetInt(int(terminal.Fd()), unix.TIOCINQ)
	if err != nil {
		t.Fatal(err)
	}
	if n != len("=\n") {
		return fmt.Sprintf("%d bytes left", n-len("=\n"))
	}
	return "nothing left"
}

func TestKeyPromptMatches(t *testing.T) {
	ref, cand := program(t, referenceEnv), program(t, candidateEnv)
	const secret = "sk-or-v1-made-up"
	for name, c := range map[string]struct {
		types, want string
		early       string         // typed before the command starts
		signal      syscall.Signal // sent once types was typed
		nonblock    bool           // the terminal is in non-blocking mode
	}{
		"a key":                        {types: secret + "\n", want: "Unable to save"},
		"a terminal that doesn't wait": {types: secret + "\n", want: "Unable to save", nonblock: true},
		"an edited key":                {types: secret + " \x7f\n", want: "Unable to save"}, // with the space it is refused
		"only the first line":          {types: secret + "\nmore\nand more", want: "Unable to save"},
		"a key with a space":           {types: secret + " x\n", want: "no whitespace"},
		"nothing":                      {types: "\n", want: "no whitespace"},
		"bytes that aren't text":       {types: secret + "\xff\n", want: "Unable to save"},
		"typed before the prompt":      {early: "has space\nmore", types: secret + "\n", want: "Unable to save"},
		"Ctrl+C":                       {types: "\x03", want: "exit status 130"},
		"Ctrl+C after a key":           {types: secret + "\x03", want: "exit status 130"},
		"Ctrl+D":                       {types: "\x04", want: "exit status 130"},
		"Ctrl+D after a key":           {types: secret + "\x04\x04", want: "Unable to save"},
		"Ctrl+Z after a key":           {types: secret + "\x1a", want: "exit status 130"},
		"Ctrl+\\ after a key":          {types: secret + "\x1c", want: "exit status 130"},
		"terminated":                   {types: secret, signal: syscall.SIGTERM, want: "exit status 130"},
		"hung up":                      {types: secret, signal: syscall.SIGHUP, want: "exit status 130"},
		"stopped":                      {types: secret, signal: syscall.SIGTSTP, want: "exit status 130"},
		"going on after a stop":        {types: secret, signal: syscall.SIGCONT, want: "exit status 130"},
	} {
		t.Run(name, func(t *testing.T) {
			shows := func(path string) string {
				root := emptyWorkspace(t)
				user, terminal := openTerminal(t)
				before, err := unix.IoctlGetTermios(int(terminal.Fd()), unix.TCGETS)
				if err != nil {
					t.Fatal(err)
				}
				screen, closed := watch(user)

				cmd := exec.Command(path, "openrouter-key")
				cmd.Dir, cmd.Env = root, shutOut(root, root)
				cmd.Stdin, cmd.Stdout, cmd.Stderr = terminal, terminal, terminal
				cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true, Setctty: true}
				if c.early != "" {
					if _, err := user.WriteString(c.early); err != nil {
						t.Fatal(err)
					}
					time.Sleep(100 * time.Millisecond)
				}
				if c.nonblock {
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
				if c.nonblock {
					time.Sleep(100 * time.Millisecond)
				}
				if _, err := user.WriteString(c.types); err != nil {
					t.Fatal(err)
				}
				if c.signal != 0 {
					time.Sleep(100 * time.Millisecond) // the terminal takes the text in on its own
					cmd.Process.Signal(c.signal)
				}
				cmd.Wait()
				after, err := unix.IoctlGetTermios(int(terminal.Fd()), unix.TCGETS)
				if err != nil {
					t.Fatal(err)
				}
				left := inputLeft(t, user, terminal, screen)
				terminal.Close() // the reader above ends once all was read
				<-closed
				if text := screen(); strings.Contains(text, "made-up") || strings.Contains(text, "sk-") {
					t.Errorf("%s shows the key: %q", path, text)
				}
				return fmt.Sprintf("%s\r\n%s\nterminal as before: %v, %s", cmd.ProcessState,
					strings.TrimPrefix(strings.TrimPrefix(screen(), strings.ReplaceAll(c.early, "\n", "\r\n")), "OpenRouter API key (hidden): \r\n"), *after == *before, left)
			}
			want, got := shows(ref), shows(cand)
			if !strings.Contains(want, c.want) || !strings.Contains(want, "terminal as before: true, nothing left") {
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
		var state string
		keyringThat(t, path, "sk-or-v1-made-up\n", func(cmd *exec.Cmd, user *os.File, _ net.Conn) {
			user.WriteString("\x03")
			cmd.Wait()
			state = cmd.ProcessState.String()
		})
		if state != "signal: interrupt" && state != "exit status 130" {
			t.Errorf("%s: %s", path, state)
		}
	}
}

// `openrouter-key | tee log`: Ctrl+C ends tee too, and writing to it must not leave the
// terminal without echo.
func TestKeyPromptIntoAPipeMatches(t *testing.T) {
	for _, path := range []string{program(t, referenceEnv), program(t, candidateEnv)} {
		for name, early := range map[string]bool{"before the prompt": true, "after the prompt": false} {
			root := emptyWorkspace(t)
			_, terminal := openTerminal(t)
			before, err := unix.IoctlGetTermios(int(terminal.Fd()), unix.TCGETS)
			if err != nil {
				t.Fatal(err)
			}
			reader, stdout, err := os.Pipe()
			if err != nil {
				t.Fatal(err)
			}
			if early {
				reader.Close()
			}
			cmd := exec.Command(path, "openrouter-key")
			cmd.Dir, cmd.Env = root, shutOut(root, root)
			cmd.Stdin, cmd.Stdout, cmd.Stderr = terminal, stdout, terminal
			cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true, Setctty: true}
			if err := cmd.Start(); err != nil {
				t.Fatal(err)
			}
			timer := time.AfterFunc(stepTimeout, func() { cmd.Process.Kill() })
			stdout.Close()
			if !early {
				if _, err := io.ReadFull(reader, make([]byte, len("OpenRouter API key (hidden): "))); err != nil {
					t.Error(err)
				}
				reader.Close()
				cmd.Process.Signal(os.Interrupt)
			}
			cmd.Wait()
			timer.Stop()
			after, err := unix.IoctlGetTermios(int(terminal.Fd()), unix.TCGETS)
			if err != nil {
				t.Fatal(err)
			}
			if got := cmd.ProcessState.String(); got != "exit status 130" || *after != *before {
				t.Errorf("%s, reader gone %s: %s, terminal as before: %v", path, name, got, *after == *before)
			}
		}
	}
}

// keyringThat runs openrouter-key, types types at the prompt, and calls asked once the
// command connects to its keyring, which is a socket of the test.
func keyringThat(t *testing.T, path, types string, asked func(cmd *exec.Cmd, user *os.File, conn net.Conn)) (seen func() string, user, terminal *os.File) {
	t.Helper()
	root := emptyWorkspace(t)
	bus, err := net.Listen("unix", filepath.Join(t.TempDir(), "bus"))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { bus.Close() })
	conns := make(chan net.Conn, 1)
	go func() {
		if conn, err := bus.Accept(); err == nil {
			conns <- conn
		}
	}()
	user, terminal = openTerminal(t)
	seen, _ = watch(user)
	cmd := exec.Command(path, "openrouter-key")
	cmd.Dir, cmd.Env = root, append(shutOut(root, root), "DBUS_SESSION_BUS_ADDRESS=unix:path="+bus.Addr().String())
	cmd.Stdin, cmd.Stdout, cmd.Stderr = terminal, terminal, terminal
	cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true, Setctty: true}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	timer := time.AfterFunc(stepTimeout, func() { cmd.Process.Kill() })
	defer timer.Stop()
	for until := time.Now().Add(stepTimeout); !strings.Contains(seen(), "(hidden): "); time.Sleep(2 * time.Millisecond) {
		if time.Now().After(until) {
			t.Fatalf("%s showed no prompt: %q", path, seen())
		}
	}
	if _, err := user.WriteString(types); err != nil {
		t.Fatal(err)
	}
	select {
	case conn := <-conns:
		defer conn.Close()
		asked(cmd, user, conn)
	case <-time.After(stepTimeout):
		t.Errorf("%s never asked the keyring", path)
		cmd.Process.Kill()
	}
	cmd.Wait()
	return seen, user, terminal
}

// The echo is back while the keyring is asked. A key pasted again then is seen, but it must
// not reach the shell.
func TestKeyPastedAgainWhileSavingIsDropped(t *testing.T) {
	for _, path := range []string{program(t, referenceEnv), program(t, candidateEnv)} {
		seen, user, terminal := keyringThat(t, path, "sk-or-v1-made-up\n", func(_ *exec.Cmd, user *os.File, conn net.Conn) {
			user.WriteString("again\n")
			time.Sleep(200 * time.Millisecond)
			conn.Close() // now it can't be saved
		})
		if left := inputLeft(t, user, terminal, seen); left != "nothing left" || !strings.Contains(seen(), "Unable to save") {
			t.Errorf("%s: %s, %q", path, left, seen())
		}
	}
}

// A closed window or a lost connection must not save the part that was typed.
func TestKeyPromptThatHangsUpSavesNothing(t *testing.T) {
	for _, path := range []string{program(t, referenceEnv), program(t, candidateEnv)} {
		for i := 0; i < 10; i++ { // the end of the input and the signal race
			root := emptyWorkspace(t)
			bus, err := net.Listen("unix", filepath.Join(t.TempDir(), "bus"))
			if err != nil {
				t.Fatal(err)
			}
			user, terminal := openTerminal(t)
			reader, stdout, err := os.Pipe()
			if err != nil {
				t.Fatal(err)
			}
			cmd := exec.Command(path, "openrouter-key")
			cmd.Dir, cmd.Env = root, append(shutOut(root, root), "DBUS_SESSION_BUS_ADDRESS=unix:path="+bus.Addr().String())
			cmd.Stdin, cmd.Stdout, cmd.Stderr = terminal, stdout, stdout
			cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true, Setctty: true}
			if err := cmd.Start(); err != nil {
				t.Fatal(err)
			}
			timer := time.AfterFunc(stepTimeout, func() { cmd.Process.Kill() })
			stdout.Close()
			if _, err := io.ReadFull(reader, make([]byte, len("OpenRouter API key (hidden): "))); err != nil {
				t.Fatal(err)
			}
			if _, err := user.WriteString("sk-half\x04"); err != nil { // Ctrl+D hands over what was typed so far
				t.Fatal(err)
			}
			time.Sleep(50 * time.Millisecond)
			user.Close()
			cmd.Wait()
			timer.Stop()
			reader.Close()
			if got := cmd.ProcessState.String(); got != "exit status 130" && got != "signal: hangup" {
				t.Errorf("%s: %s", path, got)
			}
			// Whoever connected still waits to be accepted.
			bus.(*net.UnixListener).SetDeadline(time.Now().Add(10 * time.Millisecond))
			if conn, err := bus.Accept(); err == nil {
				conn.Close()
				t.Errorf("%s wanted to save a part of the key", path)
			}
			bus.Close()
		}
	}
}

// Ctrl+C and then the rest of the key: the terminal dropped what was typed before it.
func TestKeyTypedAfterCtrlCIsNotSaved(t *testing.T) {
	for _, path := range []string{program(t, referenceEnv), program(t, candidateEnv)} {
		for _, end := range []string{"\x03", "\x1a", "\x1c"} {
			root := emptyWorkspace(t)
			bus, err := net.Listen("unix", filepath.Join(t.TempDir(), "bus"))
			if err != nil {
				t.Fatal(err)
			}
			user, terminal := openTerminal(t)
			screen, _ := watch(user)
			cmd := exec.Command(path, "openrouter-key")
			cmd.Dir, cmd.Env = root, append(shutOut(root, root), "DBUS_SESSION_BUS_ADDRESS=unix:path="+bus.Addr().String())
			cmd.Stdin, cmd.Stdout, cmd.Stderr = terminal, terminal, terminal
			cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true, Setctty: true}
			if err := cmd.Start(); err != nil {
				t.Fatal(err)
			}
			timer := time.AfterFunc(stepTimeout, func() { cmd.Process.Kill() })
			for until := time.Now().Add(stepTimeout); !strings.Contains(screen(), "(hidden): ") && time.Now().Before(until); time.Sleep(2 * time.Millisecond) {
			}
			user.WriteString("sk-half" + end)
			time.Sleep(5 * time.Millisecond)
			user.WriteString("rest\n")
			bus.(*net.UnixListener).SetDeadline(time.Now().Add(300 * time.Millisecond))
			if conn, err := bus.Accept(); err == nil {
				conn.Close()
				t.Errorf("%s wanted to save what was typed after %q", path, end)
			}
			bus.Close()
			cmd.Wait()
			timer.Stop()
			if got := cmd.ProcessState.String(); got != "exit status 130" {
				t.Errorf("%s after %q: %s", path, end, got)
			}
		}
	}
}
