package app

import (
	"context"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/bus"
	"github.com/Adeel0-0/agent-orchestra/internal/model"
	"github.com/Adeel0-0/agent-orchestra/internal/players"
	"github.com/Adeel0-0/agent-orchestra/internal/proctree"
	"github.com/Adeel0-0/agent-orchestra/internal/runner"
)

// verifyFixture is a session with a verify command, whose runner the test controls.
func verifyFixture(t *testing.T) (*reviewFixture, Session) {
	t.Helper()
	f := newReviewFixture(t)
	writeFile(t, filepath.Join(f.project, "orchestra.json"), `{"pipeline": {"verify_command": "git status --short"}}`)
	return f, f.isolated()
}

func (f *reviewFixture) lastVerifyResult(sid string) map[string]any {
	var result map[string]any
	for _, r := range must[[]Record](f.t)(f.store.Events(sid, 0, 1000)) {
		if fields := r.Fields(); fields["type"] == "verify.result" {
			result = fields
		}
	}
	return result
}

func (f *reviewFixture) verify(sid string) {
	f.t.Helper()
	if err := f.manager.Verify(sid); err != nil {
		f.t.Fatal(err)
	}
	f.manager.WaitJobs()
}

func TestVerifyThatCannotConfirmCleanupBlocksTheSession(t *testing.T) {
	f, s := verifyFixture(t)
	f.manager.runVerify = func(folder, command string, opts runner.Options) runner.Result {
		res := runner.New(folder).Run(runner.ShellCommand(command), opts)
		res.Success, res.Cleanup = false, proctree.ErrUnconfirmed // as Run reports it
		return res
	}
	f.verify(s.ID)
	result := f.lastVerifyResult(s.ID)
	if result == nil || result["ok"] != false || !strings.Contains(result["message"].(string), "could not confirm") {
		t.Fatalf("verify result %v", result)
	}
	if st := f.session(s.ID).Status; st != "cleanup_failed" {
		t.Fatalf("status = %s", st)
	}
	if !hasType(f.eventTypes(s.ID), players.Error) {
		t.Fatal("no error explains the block")
	}
	blocked := func(when string) {
		if err := f.manager.Start(s.ID, "next turn"); !isConflict(err) {
			t.Fatalf("%s: a turn started in a blocked folder: %v", when, err)
		}
		if err := f.manager.Verify(s.ID); !isConflict(err) {
			t.Fatalf("%s: Verify ran in a blocked folder: %v", when, err)
		}
	}
	blocked("right after Verify")

	f.restartManager()
	blocked("after a restart")
	if err := f.manager.Cancel(s.ID, true); err != nil {
		t.Fatal(err)
	}
	f.verify(s.ID) // the real runner again
	if result := f.lastVerifyResult(s.ID); result["ok"] != true {
		t.Fatalf("verify result after confirming %v", result)
	}
	if b := must[bool](t)(f.store.Blocked(s.ID)); b {
		t.Fatal("a Verify with confirmed cleanup left the session blocked")
	}
}

// A crash while Verify runs must leave the folder blocked, like a crash during a turn.
func TestCrashDuringVerifyKeepsTheFolderBlocked(t *testing.T) {
	f, s := verifyFixture(t)
	entered, release := make(chan struct{}), make(chan struct{})
	var once sync.Once
	unblock := func() { once.Do(func() { close(release) }) }
	t.Cleanup(unblock) // runs before the fixture waits for background jobs
	f.manager.runVerify = func(folder, command string, opts runner.Options) runner.Result {
		close(entered)
		<-release
		return runner.Result{Success: true}
	}
	if err := f.manager.Verify(s.ID); err != nil {
		t.Fatal(err)
	}
	<-entered
	if b := must[bool](t)(f.store.Blocked(s.ID)); !b {
		t.Fatal("not blocked while Verify runs")
	}
	old := f.manager
	f.restartManager() // the old server can no longer save anything, as after a crash
	unblock()
	old.WaitJobs()
	if st := f.session(s.ID).Status; st != "cleanup_failed" {
		t.Fatalf("status after the crash = %s", st)
	}
	if err := f.manager.Start(s.ID, "after the crash"); !isConflict(err) {
		t.Fatalf("a turn started after a crash during Verify: %v", err)
	}
}

func TestVerifyThatCannotSaveItsCleanupRecordDoesNotRun(t *testing.T) {
	f, s := verifyFixture(t)
	ran := false
	f.manager.runVerify = func(string, string, runner.Options) runner.Result { ran = true; return runner.Result{} }
	if _, err := f.store.conn.ExecContext(context.Background(),
		`CREATE TRIGGER no_pending BEFORE INSERT ON cleanup_pending BEGIN SELECT RAISE(ABORT,'disk problem'); END`); err != nil {
		t.Fatal(err)
	}
	if err := f.manager.Verify(s.ID); err == nil || !strings.Contains(err.Error(), "disk problem") {
		t.Fatalf("err = %v", err)
	}
	f.manager.WaitJobs()
	if ran {
		t.Fatal("Verify ran without a saved cleanup record")
	}
	if _, err := f.store.conn.ExecContext(context.Background(), "DROP TRIGGER no_pending"); err != nil {
		t.Fatal(err)
	}
	f.player(s.ID) // the folder was released: a turn can start
	if err := f.manager.Start(s.ID, "after the refused Verify"); err != nil {
		t.Fatal(err)
	}
	f.finishTurn(s.ID)
}

// A Verify that ends cleanly while its record cannot be removed stays blocked.
func TestVerifyCleanupThatCannotBeSavedKeepsTheBlock(t *testing.T) {
	f, s := verifyFixture(t)
	if _, err := f.store.conn.ExecContext(context.Background(),
		`CREATE TRIGGER keep_pending BEFORE DELETE ON cleanup_pending BEGIN SELECT RAISE(ABORT,'disk problem'); END`); err != nil {
		t.Fatal(err)
	}
	f.verify(s.ID)
	if b := must[bool](t)(f.store.Blocked(s.ID)); !b {
		t.Fatal("unblocked although that was not saved")
	}
	if err := f.manager.Start(s.ID, "next turn"); !isConflict(err) {
		t.Fatalf("start err = %v", err)
	}
}

// restartManager reopens the store and manager as a new server would, with the real
// Verify runner.
func (f *reviewFixture) restartManager() {
	f.t.Helper()
	if err := f.store.Close(); err != nil {
		f.t.Fatal(err)
	}
	f.store = openTestStore(f.t, f.data)
	f.manager = NewManager(f.store, f.factory)
}

// While Verify runs, its cleanup is still to come: confirming then would remove its
// record, and a crash would leave the folder unblocked.
func TestConfirmIsRefusedWhileVerifyRuns(t *testing.T) {
	f, s := verifyFixture(t)
	entered, release := make(chan struct{}), make(chan struct{})
	var once sync.Once
	unblock := func() { once.Do(func() { close(release) }) }
	t.Cleanup(unblock)
	f.manager.runVerify = func(string, string, runner.Options) runner.Result {
		close(entered)
		<-release
		return runner.Result{Success: true}
	}
	if err := f.manager.Verify(s.ID); err != nil {
		t.Fatal(err)
	}
	<-entered
	for _, confirm := range []bool{false, true} {
		err := f.manager.Cancel(s.ID, confirm)
		if !isConflict(err) || !strings.Contains(err.Error(), "Verify") {
			t.Fatalf("cancel(confirm=%v) while Verify runs: %v", confirm, err)
		}
	}
	// confirmStopped checks again itself, in case a confirmation got past Cancel.
	if err := f.manager.confirmStopped(s.ID); !isConflict(err) || !strings.Contains(err.Error(), "Verify") {
		t.Fatalf("confirmStopped while Verify runs: %v", err)
	}
	if b := must[bool](t)(f.store.Blocked(s.ID)); !b {
		t.Fatal("the folder was unblocked while Verify was still running")
	}
	unblock()
	f.manager.WaitJobs()
	if b := must[bool](t)(f.store.Blocked(s.ID)); b {
		t.Fatal("still blocked after a clean Verify")
	}
}

// After a failed Verify cleanup the folder's writer lock stays held, as after a failed
// turn, so the daemon and other agents cannot start work next to the leftovers.
func TestVerifyCleanupFailureKeepsTheWriterLock(t *testing.T) {
	f, s := verifyFixture(t)
	f.manager.runVerify = func(string, string, runner.Options) runner.Result {
		return runner.Result{Cleanup: proctree.ErrUnconfirmed}
	}
	f.verify(s.ID)
	lock := must[*bus.LockManager](t)(bus.NewLockManager(filepath.Join(*s.Worktree, ".orchestra")))
	current := lock.CurrentLock()
	if !lock.IsLocked() || current["task_id"] != s.ID {
		t.Fatalf("writer lock after a failed Verify: %v", current)
	}
	if left := model.LockExpiresAt(current) - model.Now(); left < blockedLeaseSecond-60 {
		t.Fatalf("the lease was not extended: %.0f s left", left)
	}
	if err := f.manager.Cancel(s.ID, true); err != nil {
		t.Fatal(err)
	}
	if lock.IsLocked() {
		t.Fatalf("confirming did not release the lock: %v", lock.CurrentLock())
	}
	if err := f.manager.Start(s.ID, "after confirming"); err != nil {
		t.Fatal(err)
	}
	f.finishTurn(s.ID)
}

// Closing the app stops a running Verify instead of leaving it behind.
func TestCloseStopsVerify(t *testing.T) {
	f, s := verifyFixture(t)
	running := make(chan struct{})
	f.manager.runVerify = func(folder, command string, opts runner.Options) runner.Result {
		close(running)
		select {
		case <-opts.Ctx.Done():
		case <-time.After(20 * time.Second):
			t.Error("Verify wasn't stopped")
		}
		return runner.Result{ExitCode: -1}
	}
	if err := f.manager.Verify(s.ID); err != nil {
		t.Fatal(err)
	}
	<-running
	f.manager.Close()
	f.manager.WaitJobs()
	if b, err := f.store.Blocked(s.ID); b || err != nil {
		t.Fatalf("blocked %v %v", b, err)
	}
}
