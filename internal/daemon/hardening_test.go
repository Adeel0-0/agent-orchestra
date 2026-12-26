package daemon

import (
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/config"
	"github.com/Adeel0-0/agent-orchestra/internal/model"
)

// Go fix 2026-12-08 (security review of the Rust daemon port): one daemon per
// workspace, a bad cursor starts at the end of the log, and the cursor temp file
// never follows a planted link.

const startWait = 10 * time.Second

// waitFor polls cond until it holds or startWait passes.
func waitFor(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(startWait)
	for !cond() {
		if time.Now().After(deadline) {
			t.Fatalf("timed out waiting for %s", what)
		}
		time.Sleep(10 * time.Millisecond)
	}
}

func exists(path string) bool {
	_, err := os.Lstat(path)
	return err == nil
}

// startInBackground runs d.Start until the returned stop is called and waits
// until it has saved its cursor (the first thing Start writes).
func startInBackground(t *testing.T, d *Daemon) (done <-chan error, stop func()) {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	ch := make(chan error, 1)
	go func() { ch <- d.Start(ctx, 20*time.Millisecond) }()
	waitFor(t, "the first daemon to save its cursor", func() bool {
		select {
		case err := <-ch:
			t.Fatalf("first daemon stopped early: %v", err)
		default:
		}
		return exists(d.cursorFile)
	})
	stopped := false
	stop = func() {
		if stopped {
			return
		}
		stopped = true
		cancel()
		select {
		case err := <-ch:
			if err != nil {
				t.Errorf("first daemon: %v", err)
			}
		case <-time.After(startWait):
			t.Error("first daemon did not stop")
		}
	}
	t.Cleanup(func() { // runs after stop
		if t.Failed() { // say what the daemon did instead
			for _, e := range d.Bus.ReadEvents(0, 1000) {
				t.Logf("event %s from %s: %v", e.EventType, e.SourceAgent, e.Payload)
			}
		}
	})
	t.Cleanup(stop)
	return ch, stop
}

func TestSecondDaemonOnTheSameWorkspaceIsRefused(t *testing.T) {
	f := newRepo(t)
	first := f.daemon("verify-lock-held")
	done, stop := startInBackground(t, first)

	second := f.daemon("verify-lock-held")
	ctx, cancel := context.WithTimeout(context.Background(), startWait)
	defer cancel()
	began := time.Now()
	err := second.Start(ctx, 20*time.Millisecond)
	if !errors.Is(err, ErrDaemonRunning) {
		t.Fatalf("second Start = %v, want ErrDaemonRunning", err)
	}
	if err.Error() != "Another Orchestra daemon is already running in this workspace." {
		t.Fatalf("error text %q", err)
	}
	if ctx.Err() != nil || time.Since(began) > startWait/2 {
		t.Fatal("second Start did not fail right away")
	}

	// The first daemon keeps running and still ships a handoff exactly once.
	select {
	case err := <-done:
		t.Fatalf("first daemon stopped: %v", err)
	default:
	}
	f.agentFinishes(second, "complete")
	waitFor(t, "the first daemon to run the pipeline", func() bool {
		return len(eventsOf(first, model.VerificationResult)) == 1 && !first.Locks.IsLocked()
	})
	stop()
	if n := len(eventsOf(first, model.VerificationStarted)); n != 1 {
		t.Fatalf("verification ran %d times", n)
	}

	// Once the first daemon stops, the lock is free again.
	third := f.daemon("verify-lock-held")
	_, stopThird := startInBackground(t, third)
	stopThird()
}

func TestTickDoesNotTakeTheDaemonLock(t *testing.T) {
	f := newRepo(t)
	first := f.daemon("verify-lock-held")
	_, stop := startInBackground(t, first)
	defer stop()
	other := f.daemon("verify-lock-held")
	if _, err := other.Tick(); err != nil {
		t.Fatalf("Tick beside a running daemon: %v", err)
	}
}

// holdDaemonLockHelper runs in a child process: it starts a daemon on the
// current folder and blocks until it is killed.
func holdDaemonLockHelper() {
	cfg := config.Default()
	cfg.WorkspaceRoot = "."
	d, err := New(cfg)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(2)
	}
	if err := d.Start(context.Background(), time.Hour); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(3)
	}
	os.Exit(4)
}

func TestDaemonLockIsFreedWhenTheHolderDies(t *testing.T) {
	f := newRepo(t)
	cmd := exec.Command(os.Args[0], "-test.run=NONE")
	cmd.Dir = f.repo
	cmd.Env = append(os.Environ(), helperEnv+"=hold-daemon-lock")
	var stderr strings.Builder
	cmd.Stderr = &stderr
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	exited := make(chan error, 1)
	go func() { exited <- cmd.Wait() }()
	cursor := filepath.Join(f.repo, ".orchestra", "daemon_cursor.json")
	waitFor(t, "the child daemon to start", func() bool {
		select {
		case err := <-exited:
			t.Fatalf("child daemon exited: %v\n%s", err, stderr.String())
		default:
		}
		return exists(cursor)
	})

	second := f.daemon("verify-lock-held")
	ctx, cancel := context.WithTimeout(context.Background(), startWait)
	defer cancel()
	if err := second.Start(ctx, 20*time.Millisecond); !errors.Is(err, ErrDaemonRunning) {
		t.Fatalf("Start beside a live child daemon = %v", err)
	}
	if err := cmd.Process.Kill(); err != nil {
		t.Fatal(err)
	}
	<-exited
	// Windows can free the lock a little after the process ends: retry briefly.
	after := f.daemon("verify-lock-held")
	deadline := time.Now().Add(lockFreeWait)
	for {
		err := startOnce(after)
		if err == nil {
			break
		}
		if !errors.Is(err, ErrDaemonRunning) || time.Now().After(deadline) {
			t.Fatalf("Start after the holder died = %v", err)
		}
		time.Sleep(50 * time.Millisecond)
	}
}

// lockFreeWait is how long a test waits for the OS to free a dead holder's lock.
const lockFreeWait = 5 * time.Second

// startOnce runs Start with a context that is already done: it takes the lock,
// saves the cursor, ticks once and returns.
func startOnce(d *Daemon) error {
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	return d.Start(ctx, time.Hour)
}

func TestLogThatShrinksWhileRunningDoesNotReplayOldHandoffs(t *testing.T) {
	f := newRepo(t)
	d := f.daemon("verify-lock-held")
	f.agentFinishes(d, "complete")
	tick(t, d)
	if n := len(eventsOf(d, model.VerificationStarted)); n != 1 {
		t.Fatalf("first handoff: %d verifications", n)
	}
	// The log is rotated: it now holds only the old handoff and is shorter
	// than the cursor.
	var handoff []byte
	data, err := os.ReadFile(d.Bus.EventsFile)
	if err != nil {
		t.Fatal(err)
	}
	for _, line := range strings.SplitAfter(string(data), "\n") {
		if strings.Contains(line, string(model.HandoffRequest)) {
			handoff = []byte(line)
		}
	}
	if len(handoff) == 0 || int64(len(handoff)) >= d.cursor {
		t.Fatalf("bad fixture: handoff %d bytes, cursor %d", len(handoff), d.cursor)
	}
	if err := os.WriteFile(d.Bus.EventsFile, handoff, 0o644); err != nil {
		t.Fatal(err)
	}
	tick(t, d)
	if n := len(eventsOf(d, model.VerificationStarted)); n != 0 {
		t.Fatalf("the old handoff ran again after the log shrank (%d verifications)", n)
	}
	if d.cursor != d.Bus.EndOffset() {
		t.Fatalf("cursor %d, want the new end %d", d.cursor, d.Bus.EndOffset())
	}
	f.agentFinishes(d, "complete")
	tick(t, d)
	if n := len(eventsOf(d, model.VerificationStarted)); n != 1 {
		t.Fatalf("new handoff after the shrink: %d verifications, want 1", n)
	}
}

func TestDaemonBuiltWhileAnotherRanReloadsTheCursor(t *testing.T) {
	f := newRepo(t)
	first := f.daemon("verify-lock-held")
	_, stop := startInBackground(t, first)
	late := f.daemon("verify-lock-held") // reads the cursor while first runs
	f.agentFinishes(late, "complete")
	waitFor(t, "the first daemon to run the pipeline", func() bool {
		return len(eventsOf(first, model.VerificationResult)) == 1 && !first.Locks.IsLocked()
	})
	stop()
	if err := startOnce(late); err != nil {
		t.Fatal(err)
	}
	if n := len(eventsOf(late, model.VerificationStarted)); n != 1 {
		t.Fatalf("the handoff ran %d times", n)
	}
	if late.cursor != late.Bus.EndOffset() {
		t.Fatalf("cursor %d, want %d", late.cursor, late.Bus.EndOffset())
	}
}

func TestCursorThatIsNotASmallRegularFileStartsAtTheEnd(t *testing.T) {
	f := newRepo(t)
	setup := f.daemon("verify-lock-held")
	f.agentFinishes(setup, "complete")
	end := setup.Bus.EndOffset()

	// Valid JSON for offset 0, padded past the 64 KiB read limit.
	big := `{"offset": 0` + strings.Repeat(" ", 70*1024) + `}`
	if err := os.WriteFile(setup.cursorFile, []byte(big), 0o644); err != nil {
		t.Fatal(err)
	}
	if got := f.daemon("verify-lock-held").cursor; got != end {
		t.Errorf("oversized cursor: %d, want the end %d", got, end)
	}
	// Just under the limit still loads.
	fits := `{"offset": 0` + strings.Repeat(" ", 60*1024) + `}`
	if err := os.WriteFile(setup.cursorFile, []byte(fits), 0o644); err != nil {
		t.Fatal(err)
	}
	if got := f.daemon("verify-lock-held").cursor; got != 0 {
		t.Errorf("cursor under the limit: %d, want 0", got)
	}

	if err := os.Remove(setup.cursorFile); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(setup.cursorFile, 0o755); err != nil {
		t.Fatal(err)
	}
	if got := f.daemon("verify-lock-held").cursor; got != end {
		t.Errorf("folder cursor: %d, want the end %d", got, end)
	}
}

func TestCursorSymlinkStartsAtTheEnd(t *testing.T) {
	f := newRepo(t)
	setup := f.daemon("verify-lock-held")
	f.agentFinishes(setup, "complete")
	end := setup.Bus.EndOffset()
	target := filepath.Join(t.TempDir(), "cursor.json")
	if err := os.WriteFile(target, []byte(`{"offset": 0}`), 0o644); err != nil {
		t.Fatal(err)
	}
	symlinkOrSkip(t, target, setup.cursorFile)
	if got := f.daemon("verify-lock-held").cursor; got != end {
		t.Errorf("symlinked cursor: %d, want the end %d", got, end)
	}
}

func TestBadCursorStartsAtTheEndOfTheLog(t *testing.T) {
	cases := []string{
		`{"offset": -1}`,
		`{"offset": -40}`,
		`{"offset": -1e12}`,
		`{"offset": -1e18}`,
		`{"offset": 1e300}`,
		`{"offset": -1e300}`,
		`{"Offset": -1}`,              // keys match in any case
		`{"offset": 0, "OFFSET": -5}`, // the last key wins
		`{"offset": 9223372036854775807}`,
		`{"offset": END+1}`, // past the end of the log
		`{"offset": END+100000}`,
		`{"offset": 1e15}`,
	}
	for _, c := range cases {
		t.Run(c, func(t *testing.T) {
			f := newRepo(t)
			setup := f.daemon("verify-lock-held")
			f.agentFinishes(setup, "complete") // an old handoff that must not run
			end := setup.Bus.EndOffset()
			text := strings.NewReplacer("END+1", fmt.Sprint(end+1), "END+100000", fmt.Sprint(end+100000)).Replace(c)
			if err := os.WriteFile(setup.cursorFile, []byte(text), 0o644); err != nil {
				t.Fatal(err)
			}

			d := f.daemon("verify-lock-held")
			if d.cursor != end {
				t.Errorf("cursor %d, want the end of the log %d", d.cursor, end)
			}
			tick(t, d)
			if n := len(eventsOf(d, model.VerificationStarted)); n != 0 {
				t.Fatalf("an old handoff ran (%d verifications)", n)
			}
			// A new handoff after the bad cursor still runs once.
			f.agentFinishes(d, "complete")
			tick(t, d)
			if n := len(eventsOf(d, model.VerificationStarted)); n != 1 {
				t.Fatalf("new handoff: %d verifications, want 1", n)
			}
		})
	}
}

func TestGoodCursorQuirksAreKept(t *testing.T) {
	f := newRepo(t)
	setup := f.daemon("verify-lock-held")
	f.agentFinishes(setup, "complete")
	end := setup.Bus.EndOffset()
	cases := map[string]int64{
		`{"offset": 0}`:                    0,
		`{"OFFSET": 0}`:                    0,
		`{"offset": -5, "Offset": 0}`:      0,   // last key wins
		`{"offset": 0, "offset": null}`:    end, // null resets
		`{"offset": "0"}`:                  end, // wrong type
		`{"offset": 0.9}`:                  0,   // truncated, as before
		`{"offset": -0.5}`:                 0,   // truncates to 0, which is not negative
		`[]`:                               end,
		`not json`:                         end,
		fmt.Sprintf(`{"offset": %d}`, end): end,
	}
	for text, want := range cases {
		if err := os.WriteFile(setup.cursorFile, []byte(text), 0o644); err != nil {
			t.Fatal(err)
		}
		if got := f.daemon("verify-lock-held").cursor; got != want {
			t.Errorf("%s: cursor %d, want %d", text, got, want)
		}
	}
}

// plantedTarget is a file outside .orchestra that a planted link points at.
func plantedTarget(t *testing.T) string {
	t.Helper()
	target := filepath.Join(t.TempDir(), "outside.txt")
	if err := os.WriteFile(target, []byte("do not touch"), 0o644); err != nil {
		t.Fatal(err)
	}
	return target
}

func checkCursorSaved(t *testing.T, d *Daemon, tmp string) {
	t.Helper()
	data, err := os.ReadFile(d.cursorFile)
	if err != nil {
		t.Fatal(err)
	}
	if want := fmt.Sprintf(`{"offset": %d}`, d.cursor); string(data) != want {
		t.Fatalf("cursor file %q, want %q", data, want)
	}
	if info, err := os.Lstat(d.cursorFile); err != nil || !info.Mode().IsRegular() {
		t.Fatalf("cursor file is not a regular file: %v", err)
	}
	if exists(tmp) {
		t.Fatal("temp file left behind")
	}
}

func symlinkOrSkip(t *testing.T, target, link string) {
	t.Helper()
	if err := os.Symlink(target, link); err != nil {
		if runtime.GOOS == "windows" {
			t.Skipf("symlinks need a privilege here: %v", err)
		}
		t.Fatal(err)
	}
}

func TestCursorTempFileDoesNotFollowASymlink(t *testing.T) {
	f := newRepo(t)
	d := f.daemon("verify-lock-held")
	tmp := filepath.Join(d.Dir, "daemon_cursor.tmp")
	target := plantedTarget(t)
	symlinkOrSkip(t, target, tmp)
	if err := d.SaveCursor(); err != nil {
		t.Fatal(err)
	}
	if data, _ := os.ReadFile(target); string(data) != "do not touch" {
		t.Fatalf("outside file changed to %q", data)
	}
	checkCursorSaved(t, d, tmp)
}

func TestCursorTempFileDoesNotFollowADanglingSymlink(t *testing.T) {
	f := newRepo(t)
	d := f.daemon("verify-lock-held")
	tmp := filepath.Join(d.Dir, "daemon_cursor.tmp")
	target := filepath.Join(t.TempDir(), "created.txt")
	symlinkOrSkip(t, target, tmp)
	if err := d.SaveCursor(); err != nil {
		t.Fatal(err)
	}
	if exists(target) {
		t.Fatal("the write created a file outside .orchestra")
	}
	checkCursorSaved(t, d, tmp)
}

func TestCursorTempFileDoesNotWriteThroughAHardLink(t *testing.T) {
	f := newRepo(t)
	d := f.daemon("verify-lock-held")
	tmp := filepath.Join(d.Dir, "daemon_cursor.tmp")
	target := plantedTarget(t)
	if err := os.Link(target, tmp); err != nil {
		t.Skipf("hard links not available here (different volumes?): %v", err)
	}
	if err := d.SaveCursor(); err != nil {
		t.Fatal(err)
	}
	if data, _ := os.ReadFile(target); string(data) != "do not touch" {
		t.Fatalf("outside file changed to %q", data)
	}
	checkCursorSaved(t, d, tmp)
}
