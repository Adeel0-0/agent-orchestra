package parity

import (
	"bufio"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"
)

// Lock holders are small test programs that take one of Orchestra's three OS locks and
// hold it until their stdin closes (see lockholder/main.go). Set these to the full
// paths of two holders to compare them. Without them, the Go holder is compared with
// itself.
const (
	referenceLockerEnv = "PARITY_REFERENCE_LOCKER"
	candidateLockerEnv = "PARITY_CANDIDATE_LOCKER"
)

const (
	// waitCheck is how long a second holder must keep waiting while the lock is held.
	waitCheck = 1500 * time.Millisecond
	// takeLimit is how long a holder may take to get a lock that is free.
	takeLimit = 10 * time.Second
)

var lockerOnce struct {
	sync.Once
	dir, path string
	err       error
}

func buildLocker(out string, extra ...string) error {
	args := append([]string{"build", "-p", "2", "-o", out}, extra...)
	cmd := exec.Command("go", append(args, "./tests/parity/lockholder")...)
	cmd.Dir = filepath.Join("..", "..")
	if text, err := cmd.CombinedOutput(); err != nil {
		return fmt.Errorf("go build lockholder: %w\n%s", err, text)
	}
	return nil
}

func locker(t *testing.T, env string) string {
	t.Helper()
	if path := os.Getenv(env); path != "" {
		if !filepath.IsAbs(path) {
			t.Fatalf("%s must be a full path, got %q", env, path)
		}
		return path
	}
	lockerOnce.Do(func() {
		lockerOnce.dir, lockerOnce.err = os.MkdirTemp("", "parity-locker")
		if lockerOnce.err != nil {
			return
		}
		lockerOnce.path = filepath.Join(lockerOnce.dir, exeName("lockholder"))
		lockerOnce.err = buildLocker(lockerOnce.path)
	})
	if lockerOnce.err != nil {
		t.Fatal(lockerOnce.err)
	}
	return lockerOnce.path
}

// holder is one running lock holder.
type holder struct {
	t     *testing.T
	name  string
	cmd   *exec.Cmd
	stdin io.WriteCloser
	lines chan string
	done  chan struct{}
}

func startHolder(t *testing.T, program, kind, folder, name string) *holder {
	t.Helper()
	cmd := exec.Command(program, kind, folder)
	cmd.Stderr = os.Stderr
	stdin, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	h := &holder{t: t, name: name, cmd: cmd, stdin: stdin, lines: make(chan string, 4), done: make(chan struct{})}
	go func() {
		sc := bufio.NewScanner(stdout)
		for sc.Scan() {
			h.lines <- strings.TrimSpace(sc.Text())
		}
		close(h.lines)
		// Only now: Wait closes the pipe, and would lose a line that isn't read yet.
		_ = cmd.Wait()
		close(h.done)
	}()
	t.Cleanup(h.kill)
	return h
}

// expect waits up to limit for the next line and checks it.
func (h *holder) expect(want string, limit time.Duration) {
	h.t.Helper()
	select {
	case line, ok := <-h.lines:
		if !ok {
			h.t.Fatalf("%s ended without printing %q", h.name, want)
		}
		if line != want {
			h.t.Fatalf("%s printed %q, want %q", h.name, line, want)
		}
	case <-time.After(limit):
		h.t.Fatalf("%s did not print %q within %s", h.name, want, limit)
	}
}

// keepsWaiting checks that the holder has started trying for the lock, then that it
// still hasn't taken it after waitCheck. Waiting for "waiting" first keeps the program's
// start-up time out of the check.
func (h *holder) keepsWaiting() {
	h.t.Helper()
	h.expect("waiting", takeLimit)
	select {
	case line, ok := <-h.lines:
		h.t.Fatalf("%s printed %q (open: %v) while the lock was held", h.name, line, ok)
	case <-time.After(waitCheck):
	}
}

// release closes stdin, so the holder releases its lock and exits.
func (h *holder) release() {
	h.t.Helper()
	h.stdin.Close()
	select {
	case <-h.done:
	case <-time.After(takeLimit):
		h.t.Fatalf("%s did not exit after its stdin closed", h.name)
	}
	if code := h.cmd.ProcessState.ExitCode(); code != 0 {
		h.t.Fatalf("%s exited with %d", h.name, code)
	}
}

// crash kills the holder, as a crash or power cut would.
func (h *holder) crash() {
	h.t.Helper()
	if err := h.cmd.Process.Kill(); err != nil {
		h.t.Fatal(err)
	}
	<-h.done
}

func (h *holder) kill() {
	h.stdin.Close()
	_ = h.cmd.Process.Kill()
	<-h.done
}

type pair struct{ first, second, name string }

// pairs is every order of the two holders, plus the candidate against itself in a
// second process: a lock that only shuts out the other language (for example a shared
// lock) must not pass.
func pairs(t *testing.T) []pair {
	ref, cand := locker(t, referenceLockerEnv), locker(t, candidateLockerEnv)
	return []pair{
		{ref, cand, "reference first, candidate second"},
		{cand, ref, "candidate first, reference second"},
		{cand, cand, "candidate first, candidate second"},
	}
}

// takeServer starts a server holder and waits until it holds the lock. Windows may
// release a lock some time after its holder's process ends, so "owned" is retried until
// takeLimit.
func takeServer(t *testing.T, program, folder, name string) *holder {
	t.Helper()
	deadline := time.Now().Add(takeLimit)
	for {
		h := startHolder(t, program, "server", folder, name)
		select {
		case line := <-h.lines:
			switch {
			case line == "locked":
				return h
			case line == "owned" && time.Now().Before(deadline):
				<-h.done
				time.Sleep(100 * time.Millisecond)
				continue
			}
			t.Fatalf("%s printed %q, want %q", name, line, "locked")
		case <-time.After(takeLimit):
			t.Fatalf("%s did not print %q within %s", name, "locked", takeLimit)
		}
	}
}

func TestOnlyOneProgramHoldsTheGuardLock(t *testing.T) {
	for _, p := range pairs(t) {
		t.Run(p.name, func(t *testing.T) {
			folder := filepath.Join(t.TempDir(), ".orchestra")
			first := startHolder(t, p.first, "guard", folder, "first holder")
			first.expect("waiting", takeLimit)
			first.expect("locked", takeLimit)
			second := startHolder(t, p.second, "guard", folder, "second holder")
			second.keepsWaiting()
			first.release()
			second.expect("locked", takeLimit)
			second.release()
		})
	}
}

func TestOnlyOneProgramHoldsTheServerLock(t *testing.T) {
	for _, p := range pairs(t) {
		t.Run(p.name, func(t *testing.T) {
			folder := t.TempDir()
			first := takeServer(t, p.first, folder, "first holder")
			second := startHolder(t, p.second, "server", folder, "second holder")
			second.expect("owned", takeLimit)
			first.release()
			takeServer(t, p.second, folder, "second holder, again").release()
		})
	}
}

// takeDaemon starts a daemon-lock holder and waits until it holds the lock. Windows may
// release a lock some time after its holder's process ends, so "running" is retried
// until takeLimit.
func takeDaemon(t *testing.T, program, folder, name string) *holder {
	t.Helper()
	deadline := time.Now().Add(takeLimit)
	for {
		h := startHolder(t, program, "daemon", folder, name)
		select {
		case line := <-h.lines:
			switch {
			case line == "locked":
				return h
			case line == "running" && time.Now().Before(deadline):
				<-h.done
				time.Sleep(100 * time.Millisecond)
				continue
			}
			t.Fatalf("%s printed %q, want %q", name, line, "locked")
		case <-time.After(takeLimit):
			t.Fatalf("%s did not print %q within %s", name, "locked", takeLimit)
		}
	}
}

// Only one daemon runs per workspace (Go PR #41): a second daemon, in either language,
// sees the lock as held and gives up at once.
func TestOnlyOneProgramHoldsTheDaemonLock(t *testing.T) {
	for _, p := range pairs(t) {
		t.Run(p.name, func(t *testing.T) {
			folder := filepath.Join(t.TempDir(), ".orchestra")
			first := takeDaemon(t, p.first, folder, "first holder")
			second := startHolder(t, p.second, "daemon", folder, "second holder")
			second.expect("running", takeLimit)
			first.release()
			takeDaemon(t, p.second, folder, "second holder, again").release()
		})
	}
}

// A lock must be free again as soon as its holder dies, without anyone cleaning up.
func TestALockIsFreedWhenItsHolderCrashes(t *testing.T) {
	for _, p := range pairs(t) {
		t.Run(p.name, func(t *testing.T) {
			guard := filepath.Join(t.TempDir(), ".orchestra")
			g := startHolder(t, p.first, "guard", guard, "guard holder")
			g.expect("waiting", takeLimit)
			g.expect("locked", takeLimit)
			g.crash()
			next := startHolder(t, p.second, "guard", guard, "next guard holder")
			next.expect("waiting", takeLimit)
			next.expect("locked", takeLimit)
			next.release()

			data := t.TempDir()
			s := takeServer(t, p.first, data, "server holder")
			s.crash()
			takeServer(t, p.second, data, "next server holder").release()

			workspace := filepath.Join(t.TempDir(), ".orchestra")
			d := takeDaemon(t, p.first, workspace, "daemon holder")
			d.crash()
			takeDaemon(t, p.second, workspace, "next daemon holder").release()
		})
	}
}

// Both programs must leave server.lock with the same contents: "0" in a new or empty
// file, and whatever was there in any other.
func TestServerLockFileContents(t *testing.T) {
	ref, cand := locker(t, referenceLockerEnv), locker(t, candidateLockerEnv)
	for _, start := range []string{"(no file)", "", "x", "0", "12"} {
		contents := map[string]string{}
		for name, program := range map[string]string{"reference": ref, "candidate": cand} {
			folder := t.TempDir()
			if start != "(no file)" {
				if err := os.WriteFile(filepath.Join(folder, "server.lock"), []byte(start), 0o600); err != nil {
					t.Fatal(err)
				}
			}
			takeServer(t, program, folder, name).release()
			data, err := os.ReadFile(filepath.Join(folder, "server.lock"))
			if err != nil {
				t.Fatal(err)
			}
			contents[name] = string(data)
		}
		if contents["reference"] != contents["candidate"] {
			t.Errorf("starting with %q: reference left %q, candidate %q", start, contents["reference"], contents["candidate"])
		}
	}
}
