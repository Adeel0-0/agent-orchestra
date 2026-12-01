package tools

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/proctree"
)

// A command that cannot be killed must not make the shell tool hang.
func TestStopReturnsWhenTheCommandCannotBeStopped(t *testing.T) {
	sh := newShell(t)
	r, err := sh.start(helperCommand(t, "sleep-long"))
	if err != nil {
		t.Fatal(err)
	}
	real := r.tree
	t.Cleanup(func() {
		if err := real.stop(proctree.Timeout); err != nil {
			t.Errorf("test command not stopped: %v", err)
		}
		if err := proctree.WaitExit(r.exited, proctree.Timeout); err != nil {
			t.Error(err)
		}
		real.close()
	})
	r.tree = &procTree{} // owns nothing, so stopping it stops nothing
	r.stopTimeout = 100 * time.Millisecond

	done := make(chan error, 1)
	go func() { done <- r.stop() }()
	select {
	case err := <-done:
		if !errors.Is(err, proctree.ErrUnconfirmed) {
			t.Fatalf("stop = %v", err)
		}
	case <-time.After(20 * time.Second):
		t.Fatal("stop hung on a command it could not stop")
	}
}

// unconfirmedShell really stops its commands but reports that it could not confirm it.
func unconfirmedShell(t *testing.T) *Shell {
	sh := newShell(t)
	sh.stopTree = func(tree *procTree, timeout time.Duration) error {
		return errors.Join(tree.stop(timeout), proctree.ErrUnconfirmed)
	}
	return sh
}

func TestFailedCleanupIsReportedHoweverTheCommandEnds(t *testing.T) {
	cases := map[string]func(t *testing.T, sh *Shell) error{
		"normal exit": func(t *testing.T, sh *Shell) error {
			_, err := sh.Run(context.Background(), echoCommand("hi"), nil, nil)
			return err
		},
		"timeout": func(t *testing.T, sh *Shell) error {
			_, err := sh.Run(context.Background(), helperCommand(t, "sleep"), 0.2, nil)
			return err
		},
		"cancel": func(t *testing.T, sh *Shell) error {
			ctx, cancel := context.WithCancel(context.Background())
			cancel()
			_, err := sh.Run(ctx, helperCommand(t, "sleep"), nil, nil)
			if !errors.Is(err, context.Canceled) {
				t.Errorf("the cancellation was lost: %v", err)
			}
			return err
		},
	}
	for name, run := range cases {
		t.Run(name, func(t *testing.T) {
			sh := unconfirmedShell(t)
			if err := run(t, sh); !errors.Is(err, proctree.ErrUnconfirmed) {
				t.Fatalf("Run = %v", err)
			}
			if err := sh.Cleanup(); !errors.Is(err, proctree.ErrUnconfirmed) {
				t.Fatalf("Cleanup = %v", err)
			}
			sh.stopTree = nil // even if stopping works again, the first failure counts
			if _, err := sh.Run(context.Background(), echoCommand("again"), nil, nil); !errors.Is(err, proctree.ErrUnconfirmed) {
				t.Fatalf("a later command ran: %v", err)
			}
		})
	}
}

func TestFailedCleanupIsKeptWhenOutputHandlingPanics(t *testing.T) {
	sh := unconfirmedShell(t)
	func() {
		defer func() { recover() }()
		sh.Run(context.Background(), echoCommand("hi"), nil, func(string) { panic("display failed") })
	}()
	if err := sh.Cleanup(); !errors.Is(err, proctree.ErrUnconfirmed) {
		t.Fatalf("Cleanup = %v", err)
	}
}

func TestCleanupSucceedsAfterOrdinaryCommands(t *testing.T) {
	sh := newShell(t)
	if _, err := sh.Run(context.Background(), echoCommand("hi"), nil, nil); err != nil {
		t.Fatal(err)
	}
	if _, err := sh.Run(context.Background(), helperCommand(t, "sleep"), 0.2, nil); err != nil {
		t.Fatal(err)
	}
	if err := sh.Cleanup(); err != nil {
		t.Fatal(err)
	}
}

func TestEveryStopProblemCountsAsFailedCleanup(t *testing.T) {
	for name, problem := range map[string]func() error{
		"another error": func() error { return errors.New("unexpected") },
		"panic":         func() error { panic("stop failed") },
	} {
		t.Run(name, func(t *testing.T) {
			sh := newShell(t)
			sh.stopTree = func(tree *procTree, timeout time.Duration) error {
				if err := tree.stop(timeout); err != nil {
					t.Error(err)
				}
				return problem()
			}
			func() {
				defer func() { recover() }()
				if _, err := sh.Run(context.Background(), echoCommand("hi"), nil, nil); !errors.Is(err, proctree.ErrUnconfirmed) {
					t.Errorf("Run = %v", err)
				}
			}()
			if err := sh.Cleanup(); !errors.Is(err, proctree.ErrUnconfirmed) {
				t.Fatalf("Cleanup = %v", err)
			}
		})
	}
}
