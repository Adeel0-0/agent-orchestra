package players

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/proctree"
	"github.com/Adeel0-0/agent-orchestra/internal/runner"
)

// unconfirmedProcess is a real process that really stops, but whose Kill reports that
// it could not confirm it.
type unconfirmedProcess struct{ CLIProcess }

func (p unconfirmedProcess) Kill() error {
	return errors.Join(p.CLIProcess.Kill(), proctree.ErrUnconfirmed)
}

func startUnconfirmed(argv []string, opts runner.StreamOptions) (CLIProcess, error) {
	proc, err := runner.StartStream(argv, opts)
	if err != nil {
		return nil, err
	}
	return unconfirmedProcess{proc}, nil
}

func newCleanupPlayer(t *testing.T, args ...string) *CLIPlayer {
	t.Helper()
	t.Setenv(helperEnv, "cli")
	p, err := NewCLIPlayer("fake", fakeBackend{args: args}, Options{Cwd: t.TempDir()})
	if err != nil {
		t.Fatal(err)
	}
	return p
}

func TestCLIPlayerReportsFailedCleanupHoweverTheTurnEnds(t *testing.T) {
	ends := map[string]func(t *testing.T) *CLIPlayer{
		"normal": func(t *testing.T) *CLIPlayer {
			p := newCleanupPlayer(t, "replay", absFixture(t, "codex_edit.jsonl"))
			p.Start = startUnconfirmed
			if err := p.Send(context.Background(), "hi", func(Event) {}); err != nil {
				t.Fatal(err)
			}
			return p
		},
		"cancelled": func(t *testing.T) *CLIPlayer {
			p := newCleanupPlayer(t, "hang", t.TempDir()+"/unused")
			p.Start = startUnconfirmed
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			err := p.Send(ctx, "hi", func(e Event) {
				if e.Type == SessionStarted {
					cancel()
				}
			})
			if !errors.Is(err, context.Canceled) {
				t.Fatalf("Send = %v", err)
			}
			return p
		},
		"panic": func(t *testing.T) *CLIPlayer {
			p := newCleanupPlayer(t, "hang", t.TempDir()+"/unused")
			p.Start = startUnconfirmed
			func() {
				defer func() { recover() }()
				p.Send(context.Background(), "hi", func(Event) { panic("emit failed") })
			}()
			return p
		},
		"failed start": func(t *testing.T) *CLIPlayer {
			p := newCleanupPlayer(t)
			p.Start = func([]string, runner.StreamOptions) (CLIProcess, error) { return nil, proctree.ErrUnconfirmed }
			if err := p.Send(context.Background(), "hi", func(Event) {}); err != nil {
				t.Fatal(err)
			}
			return p
		},
	}
	for name, end := range ends {
		t.Run(name, func(t *testing.T) {
			p := end(t)
			if err := p.Cleanup(); !errors.Is(err, proctree.ErrUnconfirmed) {
				t.Fatalf("Cleanup = %v", err)
			}
		})
	}
}

func TestCLIPlayerCleanupSucceedsForRealProcesses(t *testing.T) {
	p := newCleanupPlayer(t, "replay", absFixture(t, "codex_edit.jsonl"))
	if err := p.Send(context.Background(), "hi", func(Event) {}); err != nil {
		t.Fatal(err)
	}
	if err := p.Cleanup(); err != nil {
		t.Fatalf("after a normal turn: %v", err)
	}
	missing, err := NewCLIPlayer("missing", missingBackend{}, Options{Cwd: t.TempDir()})
	if err != nil {
		t.Fatal(err)
	}
	if err := missing.Send(context.Background(), "hi", func(Event) {}); err != nil {
		t.Fatal(err)
	}
	if err := missing.Cleanup(); err != nil {
		t.Fatalf("a CLI that never started needs no cleanup: %v", err)
	}
}

func TestCodexAppReportsFailedCleanup(t *testing.T) {
	server := newFakeAppServer(t)
	server.killErr = proctree.ErrUnconfirmed
	p := newTestCodexApp(t, Options{}, server)
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- p.Send(ctx, "x", func(Event) {}) }()
	server.handshake("thread/start")
	cancel()
	if err := AwaitSend(ctx, done, 20*time.Second); !errors.Is(err, context.Canceled) {
		t.Fatalf("Send = %v", err)
	}
	if err := p.Cleanup(); !errors.Is(err, proctree.ErrUnconfirmed) {
		t.Fatalf("Cleanup = %v", err)
	}

	failed := newTestCodexApp(t, Options{}, newFakeAppServer(t))
	failed.dial = func(string) (rpcConn, error) { return nil, proctree.ErrUnconfirmed }
	if err := failed.Send(context.Background(), "x", func(Event) {}); err != nil {
		t.Fatal(err)
	}
	if err := failed.Cleanup(); !errors.Is(err, proctree.ErrUnconfirmed) {
		t.Fatalf("Cleanup after a failed start = %v", err)
	}
}

func TestAwaitSendOnlyLimitsACancelledSend(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() {
		time.Sleep(200 * time.Millisecond)
		done <- nil
	}()
	if err := AwaitSend(ctx, done, time.Millisecond); err != nil {
		t.Fatalf("a running turn was limited: %v", err)
	}
	cancel()
	err := AwaitSend(ctx, make(chan error), 30*time.Millisecond)
	if !errors.Is(err, ErrSendStuck) || !errors.Is(err, proctree.ErrUnconfirmed) {
		t.Fatalf("stuck Send = %v", err)
	}
}

// scriptedProcess never exits until Kill.
type scriptedProcess struct {
	exitCode          int
	linesErr, killErr error
	killed            chan struct{}
	once              sync.Once
}

func (p *scriptedProcess) Lines(func(string) bool) error { return p.linesErr }
func (p *scriptedProcess) Wait() int                     { <-p.killed; return p.exitCode }
func (p *scriptedProcess) Stderr() string                { return "" }
func (p *scriptedProcess) Kill() error {
	p.once.Do(func() { close(p.killed) })
	return p.killErr
}

func TestCLIIsStoppedWhenItsOutputCannotBeRead(t *testing.T) {
	// Exit code 0: the CLI may have ended well, but some of its output is lost.
	proc := &scriptedProcess{exitCode: 0, linesErr: bufio.ErrTooLong, killErr: errors.New("unexpected"), killed: make(chan struct{})}
	p := newCleanupPlayer(t)
	p.Start = func([]string, runner.StreamOptions) (CLIProcess, error) { return proc, nil }
	var events []Event
	done := make(chan error, 1)
	go func() { done <- p.Send(context.Background(), "hi", func(e Event) { events = append(events, e) }) }()
	select {
	case err := <-done:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(10 * time.Second):
		proc.Kill()
		t.Fatal("Send waited for a CLI whose output nobody reads")
	}
	if last := events[len(events)-1]; last.Type != TurnCompleted || last.Str("stop_reason") != "error" {
		t.Fatalf("last event %+v", last)
	}
	if count(events, TurnCompleted) != 1 || count(events, Error) != 1 || !strings.Contains(events[0].Str("message"), "output") {
		t.Fatalf("events %+v", events)
	}
	if p.Cleanup() == nil {
		t.Fatal("a stop error that does not wrap ErrUnconfirmed was ignored")
	}
}

// An agent that Windows refused to put in a Job Object never ran, so the turn shows
// why, and cleanup is not reported as failed (the project is not blocked).
func TestCLIPlayerShowsAJobObjectRefusalWithoutFailingCleanup(t *testing.T) {
	p := newCleanupPlayer(t)
	p.Start = func([]string, runner.StreamOptions) (CLIProcess, error) { return nil, runner.ErrNoJobObject }
	var shown []string
	if err := p.Send(context.Background(), "hi", func(e Event) { shown = append(shown, fmt.Sprintf("%+v", e)) }); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(strings.Join(shown, "\n"), "Job Object") {
		t.Fatalf("the turn did not say why the agent was not started: %q", shown)
	}
	if err := p.Cleanup(); err != nil {
		t.Fatalf("Cleanup = %v", err)
	}
}
