package app

import (
	"context"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/bus"
	"github.com/Adeel0-0/agent-orchestra/internal/players"
)

// restart opens the same data again as a new server would, without any writer lock
// left over from the old one: only saved state may keep the project blocked.
func (f *sessionFixture) restart() {
	f.t.Helper()
	if err := f.store.Close(); err != nil {
		f.t.Fatal(err)
	}
	lock := must[*bus.LockManager](f.t)(bus.NewLockManager(filepath.Join(f.project, ".orchestra")))
	if _, err := lock.Release("", true); err != nil {
		f.t.Fatal(err)
	}
	f.store = openTestStore(f.t, f.data)
	f.manager = NewManager(f.store, f.factory)
}

func (f *sessionFixture) exec(sql string) {
	f.t.Helper()
	if _, err := f.store.conn.ExecContext(context.Background(), sql); err != nil {
		f.t.Fatal(err)
	}
}

// A turn's last event is saved before its cleanup ends. A crash in between must not
// unblock the project.
func TestCrashDuringCleanupKeepsTheProjectBlocked(t *testing.T) {
	f := newSessionFixture(t)
	entered, release := make(chan struct{}), make(chan struct{})
	var once sync.Once
	unblock := func() { once.Do(func() { close(release) }) }
	t.Cleanup(unblock)
	f.player.onCleanup = func() error {
		close(entered)
		<-release
		return nil
	}
	f.player.proceed.Set()
	f.start("finish, then crash")
	<-entered
	if st := f.status(); st != "idle" {
		t.Fatalf("status during cleanup = %s", st)
	}

	old := f.manager
	f.player = newControlledPlayer()
	f.player.proceed.Set()
	f.restart() // the old server can no longer save anything, as after a crash
	startErr := f.manager.Start(f.sid, "after the crash")
	unblock()
	old.Wait(f.sid)
	if !isConflict(startErr) {
		t.Fatalf("a turn started although cleanup was never confirmed: %v", startErr)
	}
	if st := f.status(); st != "cleanup_failed" {
		t.Fatalf("status after the crash = %s (the UI needs it to offer confirmation)", st)
	}
	if err := f.manager.Cancel(f.sid, true); err != nil {
		t.Fatal(err)
	}
	f.start("after confirmation")
	f.manager.Wait(f.sid)
	if st := f.status(); st != "idle" {
		t.Fatalf("status = %s", st)
	}
}

func TestEveryTurnEndingStaysBlockedUntilCleanupIsSaved(t *testing.T) {
	for _, reason := range []string{"end_turn", "error", "cancelled", "something new"} {
		t.Run(reason, func(t *testing.T) {
			f := newStoreFixture(t)
			sid := f.session().ID
			must[Record](t)(f.store.Append(sid, map[string]any{"type": "message.user", "text": "hi"}, nil))
			must[Record](t)(f.store.Append(sid, map[string]any{"type": "turn.completed", "stop_reason": reason}, nil))
			f.reopen()
			f.reopen() // the block must also survive a second restart
			if blocked := must[[]BlockedSession](t)(f.store.BlockedSessions()); len(blocked) != 1 || blocked[0].ID != sid {
				t.Fatalf("blocked = %+v", blocked)
			}
			if s := must[Session](t)(f.store.Session(sid)); s.Status != "cleanup_failed" {
				t.Fatalf("status = %s", s.Status)
			}
		})
	}
}

// If cleanup_failed itself cannot be saved, the project must still be blocked, and the
// user must still be able to confirm.
func TestUnsavedCleanupFailureStillBlocksAndCanBeConfirmed(t *testing.T) {
	const trigger = `CREATE TRIGGER no_cleanup_failed BEFORE UPDATE OF status ON sessions
		WHEN NEW.status='cleanup_failed' BEGIN SELECT RAISE(ABORT,'disk problem'); END`
	fail := func(t *testing.T) *sessionFixture {
		f := newSessionFixture(t)
		f.exec(trigger)
		f.player.cleanupErr = errors.New("still running")
		f.player.proceed.Set()
		f.start("cleanup fails and cannot be saved")
		f.manager.Wait(f.sid)
		if err := f.manager.Start(f.sid, "unsafe retry"); !isConflict(err) {
			t.Fatalf("retry err = %v", err)
		}
		f.player.cleanupErr = nil
		return f
	}
	t.Run("confirmed without a restart", func(t *testing.T) {
		f := fail(t)
		if err := f.manager.Cancel(f.sid, false); !isConflict(err) {
			t.Fatalf("cancel without confirmation err = %v", err)
		}
		if err := f.manager.Cancel(f.sid, true); err != nil {
			t.Fatal(err)
		}
		f.start("after confirmation")
		f.manager.Wait(f.sid)
	})
	t.Run("confirmed after a restart", func(t *testing.T) {
		f := fail(t)
		f.exec("DROP TRIGGER no_cleanup_failed")
		f.restart()
		if err := f.manager.Start(f.sid, "after restart"); !isConflict(err) {
			t.Fatalf("the block did not survive a restart: %v", err)
		}
		if err := f.manager.Cancel(f.sid, true); err != nil {
			t.Fatal(err)
		}
		f.start("after confirmation")
		f.manager.Wait(f.sid)
	})
}

// Confirming must wait for an agent that is still running inside Orchestra itself:
// the user cannot see or stop it.
func TestConfirmIsRefusedWhileAStuckAgentIsStillRunning(t *testing.T) {
	f := newSessionFixture(t)
	f.manager.sendStopLimit = 50 * time.Millisecond
	release := make(chan struct{})
	var once sync.Once
	unblock := func() { once.Do(func() { close(release) }) }
	t.Cleanup(unblock)
	f.player.send = func(context.Context, string, func(players.Event)) error {
		f.player.started.Set()
		<-release
		return nil
	}
	f.start("ignore cancellation")
	f.player.started.Wait(t)
	if err := f.manager.Cancel(f.sid, false); err != nil {
		t.Fatal(err)
	}
	if err := f.manager.Cancel(f.sid, true); !isConflict(err) {
		t.Fatalf("confirmed while the agent was still running: %v", err)
	}
	if err := f.manager.Start(f.sid, "beside the stuck agent"); !isConflict(err) {
		t.Fatalf("start err = %v", err)
	}
	unblock()
	deadline := time.Now().Add(10 * time.Second)
	for {
		err := f.manager.Cancel(f.sid, true)
		if err == nil {
			break
		}
		if !isConflict(err) || time.Now().After(deadline) {
			t.Fatalf("confirm after the agent returned: %v", err)
		}
		time.Sleep(10 * time.Millisecond)
	}
	if st := f.status(); st != "cancelled" {
		t.Fatalf("status = %s", st)
	}
}

func approveAndLeaveSomethingRunning(p *scriptedPlayer, n int, prompt string, emit func(players.Event)) error {
	say(emit, "Good.\nVERDICT: APPROVE")
	done(emit)
	p.cleanupErr = errors.New("still running")
	return nil
}

func TestRelayFailsWhenTheReviewersCleanupFails(t *testing.T) {
	rf := newRunFixture(t)
	rf.scripts["codex"] = func(p *scriptedPlayer, n int, prompt string, emit func(players.Event)) error {
		edit(p, "greeting.txt", "hello\n", emit)
		done(emit)
		return nil
	}
	rf.scripts["claude"] = approveAndLeaveSomethingRunning
	req, _ := ParseRunRequest(map[string]any{"kind": "relay", "prompt": "x",
		"implementer": map[string]any{"player": "codex"}, "reviewer": map[string]any{"player": "claude"}})
	run := rf.wait(must[Run](t)(rf.manager.StartRun(rf.pid, req)).ID)
	if run.Status != runFailed {
		t.Fatalf("relay ended as %s after failed cleanup: %+v", run.Status, run.State)
	}
}

func TestRaceDoesNotCountAnEntrantWhoseCleanupFailed(t *testing.T) {
	rf := newRunFixture(t)
	rf.scripts["codex"] = approveAndLeaveSomethingRunning
	rf.scripts["claude"] = approveAndLeaveSomethingRunning
	req, _ := ParseRunRequest(map[string]any{"kind": "race", "prompt": "x",
		"entrants": []any{map[string]any{"player": "codex"}, map[string]any{"player": "claude"}}})
	run := rf.wait(must[Run](t)(rf.manager.StartRun(rf.pid, req)).ID)
	if run.Status != runFailed || !strings.Contains(strings.Join(run.State.Notes, "\n"), "cleanup") {
		t.Fatalf("race ended as %s: %+v", run.Status, run.State)
	}
}

// Even a confirmed cleanup must be saved before the project is unblocked.
func TestCleanupThatCannotBeSavedKeepsTheProjectBlocked(t *testing.T) {
	f := newSessionFixture(t)
	f.exec(`CREATE TRIGGER keep_pending BEFORE DELETE ON cleanup_pending BEGIN SELECT RAISE(ABORT,'disk problem'); END`)
	f.player.proceed.Set()
	f.start("clean, but cannot be saved")
	f.manager.Wait(f.sid)
	if st := f.status(); st != "cleanup_failed" {
		t.Fatalf("status = %s", st)
	}
	if err := f.manager.Cancel(f.sid, true); err == nil {
		t.Fatal("a confirmation that was not saved reported success")
	}
	if err := f.manager.Start(f.sid, "unsafe retry"); !isConflict(err) {
		t.Fatalf("retry err = %v", err)
	}
	f.exec("DROP TRIGGER keep_pending")
	if err := f.manager.Cancel(f.sid, true); err != nil {
		t.Fatal(err)
	}
	f.start("after confirmation")
	f.manager.Wait(f.sid)
}

// A second confirmation that waited behind the first one, and behind a new turn, must
// not release that turn.
func TestDelayedConfirmationCannotReleaseANewTurn(t *testing.T) {
	f := newSessionFixture(t)
	f.player.cleanupErr = errors.New("still running")
	f.player.proceed.Set()
	f.start("cleanup fails")
	f.manager.Wait(f.sid)
	if err := f.manager.Cancel(f.sid, true); err != nil {
		t.Fatal(err)
	}
	if err := f.manager.confirmStopped(f.sid); err != nil {
		t.Fatalf("a repeated confirmation should do nothing: %v", err)
	}

	f.player = newControlledPlayer()
	f.start("new turn")
	f.player.started.Wait(t)
	if err := f.manager.confirmStopped(f.sid); !isConflict(err) { // the delayed one
		t.Fatalf("delayed confirmation err = %v", err)
	}
	s := must[Session](t)(f.store.Session(f.sid))
	other := must[Session](t)(f.store.CreateSession(s.ProjectID, "claude", nil, "edit", nil, nil))
	err := f.manager.Start(other.ID, "beside the new turn")
	if !isConflict(err) || !strings.Contains(err.Error(), "Another session is running") {
		t.Fatalf("start beside a running turn err = %v", err)
	}
	f.player.proceed.Set()
	f.manager.Wait(f.sid)
	if st := f.status(); st != "idle" {
		t.Fatalf("the new turn ended as %s", st)
	}
}

// useLinkedData reopens the fixture with a data folder that is reached through a link
// (a junction on Windows), so saved worktree paths contain that link.
func (f *reviewFixture) useLinkedData() {
	f.t.Helper()
	target, link := filepath.Join(f.root, "real-data"), filepath.Join(f.root, "linked-data")
	if err := os.Mkdir(target, 0o700); err != nil {
		f.t.Fatal(err)
	}
	if runtime.GOOS == "windows" {
		if out, err := exec.Command("cmd.exe", "/c", "mklink", "/J", link, target).CombinedOutput(); err != nil {
			f.t.Fatalf("mklink /J: %v %s", err, out)
		}
	} else if err := os.Symlink(target, link); err != nil {
		f.t.Fatal(err)
	}
	f.manager.Close()
	if err := f.store.Close(); err != nil {
		f.t.Fatal(err)
	}
	f.store = openTestStore(f.t, link)
	f.manager = NewManager(f.store, f.factory)
	f.pid = must[Project](f.t)(f.store.AddProject(f.project)).ID
}

// Review actions and turns must block each other even when the data folder is a link
// and the writer lease is gone.
func TestReviewHoldsResolveALinkedDataFolder(t *testing.T) {
	f := newReviewFixture(t)
	f.useLinkedData()
	dropLease := func(folder string) {
		lock := must[*bus.LockManager](t)(bus.NewLockManager(filepath.Join(folder, ".orchestra")))
		if _, err := lock.Release("", true); err != nil {
			t.Fatal(err)
		}
	}

	blocked := f.isolated()
	if err := f.store.UpdateSession(blocked.ID, map[string]any{"status": "cleanup_failed"}); err != nil {
		t.Fatal(err)
	}
	if release, err := f.manager.hold(blocked.ID, 60, *blocked.Worktree); !isConflict(err) {
		if err == nil {
			release()
		}
		t.Errorf("a review action could start in a blocked folder: %v", err)
	}

	held := f.isolated()
	release, err := f.manager.hold(held.ID, 60, *held.Worktree)
	if err != nil {
		t.Fatal(err)
	}
	defer release()
	dropLease(*held.Worktree)
	if err := f.manager.Start(held.ID, "during a review action"); !isConflict(err) {
		f.player(held.ID).proceed.Set()
		f.manager.Wait(held.ID)
		t.Errorf("a turn started during a review action: %v", err)
	}
}

// A closed session must stay closed, whatever happens with its cleanup record.
func TestPendingCleanupNeverReopensAClosedSession(t *testing.T) {
	for _, status := range []string{statusMerged, statusDiscarded} {
		t.Run(status, func(t *testing.T) {
			f := newSessionFixture(t)
			must[Record](t)(f.store.Append(f.sid, map[string]any{"type": "message.user", "text": "hi"}, nil))
			if err := f.store.UpdateSession(f.sid, map[string]any{"status": status}); err != nil {
				t.Fatal(err)
			}
			f.restart()
			if st := f.status(); st != status {
				t.Fatalf("status after a restart = %s", st)
			}
			if blocked := must[bool](t)(f.store.Blocked(f.sid)); !blocked {
				t.Fatal("closing the session removed the cleanup record")
			}
			if err := f.manager.Cancel(f.sid, true); err != nil {
				t.Fatal(err)
			}
			if st := f.status(); st != status {
				t.Fatalf("status after confirming = %s", st)
			}
			if blocked := must[bool](t)(f.store.Blocked(f.sid)); blocked {
				t.Fatal("still blocked after confirming")
			}
		})
	}
}
