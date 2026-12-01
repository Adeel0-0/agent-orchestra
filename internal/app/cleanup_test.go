package app

import (
	"context"
	"errors"
	"path/filepath"
	"testing"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/bus"
	"github.com/Adeel0-0/agent-orchestra/internal/players"
	"github.com/Adeel0-0/agent-orchestra/internal/proctree"
	"github.com/Adeel0-0/agent-orchestra/internal/runner"
)

// An agent that ignores cancellation must end as cleanup_failed, not stay "cancelling".
func TestSessionCancelIsBoundedWhenTheAgentNeverReturns(t *testing.T) {
	f := newSessionFixture(t)
	f.manager.sendStopLimit = 100 * time.Millisecond
	release := make(chan struct{})
	returned := make(chan struct{})
	f.player.send = func(ctx context.Context, prompt string, emit func(players.Event)) error {
		defer close(returned)
		f.player.started.Set()
		<-release
		emit(players.NewEvent(players.TextDelta, map[string]any{"text": "too late"}))
		return nil
	}
	f.start("ignore cancellation")
	f.player.started.Wait(t)

	done := make(chan error, 1)
	go func() { done <- f.manager.Cancel(f.sid, false) }()
	select {
	case err := <-done:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(20 * time.Second):
		close(release)
		t.Fatalf("cancel hung; status = %s", f.status())
	}
	if st := f.status(); st != "cleanup_failed" {
		t.Fatalf("status = %s", st)
	}
	before := len(f.events())
	close(release)
	<-returned
	if after := len(f.events()); after != before {
		t.Fatalf("the stuck agent added %d events after its turn ended", after-before)
	}
	if err := f.manager.Start(f.sid, "unsafe retry"); !isConflict(err) {
		t.Fatalf("retry err = %v", err)
	}
}

// gitBackend is a CLI backend that runs `git --version`: a real process that ends at once.
type gitBackend struct{}

func (gitBackend) BuildCommand(string, players.Options) ([]string, *string) {
	return []string{"git", "--version"}, nil
}
func (gitBackend) NewMapper(cwd string) players.Mapper { return players.NewCodexMapper(cwd) }

type unconfirmedProcess struct{ players.CLIProcess }

func (p unconfirmedProcess) Kill() error {
	return errors.Join(p.CLIProcess.Kill(), proctree.ErrUnconfirmed)
}

// The whole chain with a real CLIPlayer and a real process: only the result of the
// final check is replaced. (The old tests used a fake agent with its own cleanup hook,
// so they passed although no real agent had one.)
func TestRealCLIPlayerCleanupDecidesWhetherTheProjectIsBlocked(t *testing.T) {
	f := newSessionFixture(t)
	fail := false
	f.manager.factory = func(_ Session, cwd string) (players.Player, error) {
		p, err := players.NewCLIPlayer("codex", gitBackend{}, players.Options{Cwd: cwd})
		if err != nil || !fail {
			return p, err
		}
		p.Start = func(argv []string, opts runner.StreamOptions) (players.CLIProcess, error) {
			proc, err := runner.StartStream(argv, opts)
			if err != nil {
				return nil, err
			}
			return unconfirmedProcess{proc}, nil
		}
		return p, nil
	}
	lock := func() *bus.LockManager {
		return must[*bus.LockManager](t)(bus.NewLockManager(filepath.Join(f.project, ".orchestra")))
	}

	f.start("cleanup works")
	f.manager.Wait(f.sid)
	if st := f.status(); st != "idle" || lock().IsLocked() {
		t.Fatalf("after a confirmed stop: status %s, locked %v", st, lock().IsLocked())
	}

	fail = true
	f.start("cleanup fails")
	f.manager.Wait(f.sid)
	if st := f.status(); st != "cleanup_failed" || !lock().IsLocked() {
		t.Fatalf("after a failed cleanup: status %s, locked %v", st, lock().IsLocked())
	}
	s := must[Session](t)(f.store.Session(f.sid))
	other := must[Session](t)(f.store.CreateSession(s.ProjectID, "claude", nil, "edit", nil, nil))
	if err := f.manager.Start(other.ID, "same folder"); !isConflict(err) {
		t.Fatalf("another session started: %v", err)
	}

	// The block must not depend on this process's memory or on the writer lock.
	f.manager.Close()
	if err := f.store.Close(); err != nil {
		t.Fatal(err)
	}
	if _, err := lock().Release("", true); err != nil {
		t.Fatal(err)
	}
	f.store = openTestStore(t, f.data)
	factory := f.manager.factory
	f.manager = NewManager(f.store, factory)
	if err := f.manager.Start(other.ID, "after restart"); !isConflict(err) {
		t.Fatalf("the block did not survive a restart: %v", err)
	}

	fail = false
	if err := f.manager.Cancel(f.sid, true); err != nil {
		t.Fatal(err)
	}
	if err := f.manager.Start(other.ID, "after confirmation"); err != nil {
		t.Fatal(err)
	}
	f.manager.Wait(other.ID)
}
