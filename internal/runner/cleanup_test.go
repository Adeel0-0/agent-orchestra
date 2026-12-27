package runner

import (
	"bytes"
	"errors"
	"os"
	"testing"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/proctree"
)

const unblockLimit = 20 * time.Second

// startUnstoppable starts a real process, then swaps its group for one that owns
// nothing, so every attempt to stop the process fails.
func startUnstoppable(t *testing.T, opts StreamOptions) *Process {
	t.Helper()
	opts.Env = map[string]string{helperEnv: "sleep-long"}
	p, err := StartStream([]string{os.Args[0], "-test.run=NONE"}, opts)
	if err != nil {
		t.Fatal(err)
	}
	real := p.group
	t.Cleanup(func() {
		p.reap()
		if err := real.confirmStopped(proctree.Timeout); err != nil {
			t.Errorf("test process not stopped: %v", err)
		}
		if err := proctree.WaitExit(p.reaped, unblockLimit); err != nil {
			t.Error(err)
		}
		real.close()
	})
	p.group = &processGroup{}
	p.stopTimeout, p.reapTimeout = 100*time.Millisecond, 100*time.Millisecond
	return p
}

func within(t *testing.T, what string, done <-chan error) error {
	t.Helper()
	select {
	case err := <-done:
		return err
	case <-time.After(unblockLimit):
		t.Fatalf("%s hung on a process that could not be stopped", what)
		return nil
	}
}

// A process that cannot be killed must not make Kill (and so the turn) hang.
func TestKillReturnsWhenTheProcessCannotBeStopped(t *testing.T) {
	p := startUnstoppable(t, StreamOptions{})
	run := func(f func() error) <-chan error {
		done := make(chan error, 1)
		go func() { done <- f() }()
		return done
	}
	lines := run(func() error { return p.Lines(func(string) bool { return true }) })
	wait := run(func() error {
		if code := p.Wait(); code != -1 {
			t.Errorf("exit code %d from an abandoned process", code)
		}
		return nil
	})

	if err := within(t, "Kill", run(p.Kill)); !errors.Is(err, proctree.ErrUnconfirmed) {
		t.Fatalf("Kill = %v", err)
	}
	if err := within(t, "Lines", lines); !errors.Is(err, proctree.ErrUnconfirmed) {
		t.Fatalf("Lines = %v", err)
	}
	within(t, "Wait", wait)
	if err := p.Kill(); !errors.Is(err, proctree.ErrUnconfirmed) {
		t.Fatalf("the first result was not kept: %v", err)
	}
}

// Codex reads stdin; a write it never reads must not block cleanup either.
func TestStdinIsReleasedWhenTheProcessCannotBeStopped(t *testing.T) {
	p := startUnstoppable(t, StreamOptions{Interactive: true})
	write := make(chan error, 1)
	go func() { write <- p.WriteLine(bytes.Repeat([]byte("x"), 4<<20)) }() // more than a pipe holds
	select {
	case err := <-write:
		t.Fatalf("the write should be blocked: %v", err)
	case <-time.After(300 * time.Millisecond):
	}
	if err := p.Kill(); !errors.Is(err, proctree.ErrUnconfirmed) {
		t.Fatalf("Kill = %v", err)
	}
	if err := within(t, "WriteLine", write); err == nil {
		t.Fatal("the blocked write reported success")
	}
	closed := make(chan error, 1)
	go func() { p.CloseStdin(); closed <- nil }()
	within(t, "CloseStdin", closed)
}

func TestKillConfirmsANormalStopAndALeftover(t *testing.T) {
	for _, mode := range []string{"sleep-long", "spawn-exit"} {
		p, err := StartStream([]string{os.Args[0], "-test.run=NONE"}, StreamOptions{
			Env: map[string]string{helperEnv: mode, "MARKER": t.TempDir() + "/unused"},
		})
		if err != nil {
			t.Fatal(err)
		}
		if mode == "spawn-exit" {
			p.Lines(func(string) bool { return true })
			p.Wait()
		}
		if err := p.Kill(); err != nil {
			t.Errorf("%s: %v", mode, err)
		}
	}
}

// A panic while stopping must not turn into a clean result on the next call. It is an ordinary
// panic on purpose: with a nil pointer, Windows stores the processor's state on the goroutine's
// small stack, and on processors with AMX that overwrites other memory (golang/go#81238). The
// test program then crashed now and then, long after this test.
func TestKillThatPanicsIsNeverClean(t *testing.T) {
	p := startUnstoppable(t, StreamOptions{})
	p.confirm = func(*processGroup, time.Duration) error { panic("stop failed") }
	func() {
		defer func() {
			if recover() == nil {
				t.Error("Kill did not panic; this test needs another way to make it")
			}
		}()
		p.Kill()
	}()
	if err := p.Kill(); !errors.Is(err, proctree.ErrUnconfirmed) {
		t.Fatalf("second Kill = %v", err)
	}
	select {
	case <-p.abandoned:
	default:
		t.Fatal("the process was not abandoned")
	}
}
