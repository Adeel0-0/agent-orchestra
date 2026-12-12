//! Blocked projects after crashes, failed cleanups and unsaved records, ported from
//! Go's `internal/app/cleanup_recovery_test.go` and the real CLI player's test in
//! `cleanup_test.go`. Each test names the Go test it matches.

use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::app::gitread::tests::have_git;
use crate::players::{CliBackend, CliPlayer, CliProcess, CodexMapper, Mapper, Options, StartFn};
use crate::runner::{StreamError, Unconfirmed};

const KEEP_PENDING: &str = "CREATE TRIGGER keep_pending BEFORE DELETE ON cleanup_pending BEGIN SELECT RAISE(ABORT,'disk problem'); END";
const NO_CLEANUP_FAILED: &str = "CREATE TRIGGER no_cleanup_failed BEFORE UPDATE OF status ON sessions WHEN NEW.status='cleanup_failed' BEGIN SELECT RAISE(ABORT,'disk problem'); END";

impl Fixture {
    /// Go's `restart`: opens the same data again as a new server would, without any
    /// writer lock left over from the old one: only saved state may keep the project
    /// blocked. The old manager can save nothing more.
    fn restart(&mut self) {
        lock(&self.store).take().unwrap().close().unwrap();
        let dir = self.project.join(".orchestra");
        let writer = LockManager::new(&dir.to_string_lossy()).unwrap();
        writer.release("", true).unwrap();
        self.store = Arc::new(Mutex::new(Some(crate::store::tests::open_store(
            &self.data,
        ))));
        self.new_manager();
    }

    fn sql(&self, sql: &str) {
        let store = lock(&self.store);
        let conn = store.as_ref().unwrap().connection();
        conn.execute_batch(sql).unwrap();
    }

    /// Starts a turn that ends by itself, and waits for it.
    fn run(&self, prompt: &str) {
        self.player().proceed.set();
        self.start(prompt);
        self.manager.wait(&self.sid);
    }

    #[track_caller]
    fn refuses_a_turn(&self) {
        let err = self.start_err(&self.sid, &s("unsafe retry"));
        assert!(is_conflict(&err), "{err:?}");
    }
}

/// Go: `TestCrashDuringCleanupKeepsTheProjectBlocked`. A turn's last event is saved
/// before its cleanup ends; a crash in between must not unblock the project.
#[test]
fn crash_during_cleanup_keeps_the_project_blocked() {
    let mut f = Fixture::new("crash-in-cleanup");
    let (entered, release) = (Arc::<Gate>::default(), Arc::<Gate>::default());
    let (seen, go) = (Arc::clone(&entered), Arc::clone(&release));
    f.player().set_on_cleanup(Box::new(move || {
        seen.set();
        go.wait_long();
    }));
    f.player().proceed.set();
    f.start("finish, then crash");
    entered.wait();
    assert_eq!(f.status(), "idle");

    let old = Arc::clone(&f.manager);
    *lock(&f.player) = ControlledPlayer::new();
    f.restart(); // the old server can no longer save anything, as after a crash
    let refused = f.manager.start(&f.sid, &s("after the crash"), &[]);
    release.set();
    old.wait(&f.sid);
    assert!(matches!(refused, Err(ApiError::Conflict(_))), "{refused:?}");
    // The UI needs this status to offer the confirmation.
    assert_eq!(f.status(), "cleanup_failed");
    f.manager.cancel(&f.sid, true).unwrap();
    f.run("after confirmation");
    assert_eq!(f.status(), "idle");
}

/// A turn whose cleanup failed while `cleanup_failed` itself could not be saved.
fn unsaved_failure(name: &str) -> Fixture {
    let f = Fixture::new(name);
    f.sql(NO_CLEANUP_FAILED);
    f.player().set_cleanup_err("still running");
    f.run("cleanup fails and cannot be saved");
    f.refuses_a_turn();
    *lock(&f.player) = ControlledPlayer::new();
    f
}

/// Go: `TestUnsavedCleanupFailureStillBlocksAndCanBeConfirmed` (both cases).
#[test]
fn unsaved_cleanup_failure_still_blocks_and_can_be_confirmed() {
    let f = unsaved_failure("unsaved-failure");
    assert!(is_conflict(&f.manager.cancel(&f.sid, false).unwrap_err()));
    f.manager.cancel(&f.sid, true).unwrap();
    f.run("after confirmation");
    drop(f);

    let mut f = unsaved_failure("unsaved-failure-restart");
    f.sql("DROP TRIGGER no_cleanup_failed");
    f.restart();
    f.refuses_a_turn();
    f.manager.cancel(&f.sid, true).unwrap();
    f.run("after confirmation");
}

/// Go: `TestCleanupThatCannotBeSavedKeepsTheProjectBlocked`. Even a confirmed cleanup
/// must be saved before the project is unblocked.
#[test]
fn cleanup_that_cannot_be_saved_keeps_the_project_blocked() {
    let f = Fixture::new("unsaved-cleanup");
    f.sql(KEEP_PENDING);
    f.run("clean, but cannot be saved");
    assert_eq!(f.status(), "cleanup_failed");
    assert!(
        f.manager.cancel(&f.sid, true).is_err(),
        "a confirmation that was not saved reported success"
    );
    f.refuses_a_turn();
    f.sql("DROP TRIGGER keep_pending");
    f.manager.cancel(&f.sid, true).unwrap();
    f.run("after confirmation");
}

/// Go: `TestDelayedConfirmationCannotReleaseANewTurn`. A second confirmation that
/// waited behind the first one, and behind a new turn, must not release that turn.
#[test]
fn delayed_confirmation_cannot_release_a_new_turn() {
    let f = Fixture::new("delayed-confirmation");
    f.player().set_cleanup_err("still running");
    f.run("cleanup fails");
    f.manager.cancel(&f.sid, true).unwrap();
    f.manager.confirm_stopped(&f.sid).unwrap(); // repeated: does nothing

    *lock(&f.player) = ControlledPlayer::new();
    f.start("new turn");
    f.player().started.wait();
    let err = f.manager.confirm_stopped(&f.sid).unwrap_err(); // the delayed one
    assert!(is_conflict(&err), "{err:?}");
    let pid = f.with_store(|st| st.session(&f.sid)).project_id;
    let other = f.with_store(|st| Ok(new_session(st, &pid, "claude")));
    let err = f.start_err(&other, &s("beside the new turn"));
    assert!(is_conflict(&err));
    assert!(
        err.to_string().contains("Another session is running"),
        "{err}"
    );
    f.player().proceed.set();
    f.manager.wait(&f.sid);
    assert_eq!(f.status(), "idle");
}

/// Go: `TestPendingCleanupNeverReopensAClosedSession` (both cases), with the manager's
/// own confirmation; the store's part is in `store_tests.rs`.
#[test]
fn confirming_never_reopens_a_closed_session() {
    for status in ["merged", "discarded"] {
        let mut f = Fixture::new(&format!("closed-{status}"));
        f.with_store(|st| {
            let user = event("message.user", vec![("text", s("hi"))]);
            st.append(&f.sid, &user, None)
        });
        f.with_store(|st| st.update_session_status(&f.sid, status));
        f.restart();
        assert_eq!(f.status(), status);
        assert!(f.with_store(|st| st.blocked(&f.sid)));
        f.manager.cancel(&f.sid, true).unwrap();
        assert_eq!(f.status(), status);
        assert!(!f.with_store(|st| st.blocked(&f.sid)), "still blocked");
    }
}

/// Go's `gitBackend`: any real program that ends by itself will do.
struct GitBackend;

impl CliBackend for GitBackend {
    fn build_command(&self, _: &str, _: &Options) -> (Vec<String>, Option<String>) {
        (vec!["git".to_owned(), "--version".to_owned()], None)
    }

    fn new_mapper(&self, cwd: &str) -> Box<dyn Mapper> {
        Box::new(CodexMapper::new(cwd))
    }
}

/// Go's `unconfirmedProcess`: a real process whose stop is reported as unconfirmed.
struct UnconfirmedProcess(Arc<dyn CliProcess>);

impl CliProcess for UnconfirmedProcess {
    fn lines(&self, f: &mut dyn FnMut(&str) -> bool) -> Result<(), StreamError> {
        self.0.lines(f)
    }
    fn wait(&self) -> i64 {
        self.0.wait()
    }
    fn kill(&self) -> Result<(), Unconfirmed> {
        let first = self.0.kill().err();
        Err(Unconfirmed::join(first, Unconfirmed::plain()))
    }
    fn stderr(&self) -> String {
        self.0.stderr()
    }
}

/// A factory of real CLI players whose cleanup fails while `fail` is set.
fn real_players(fail: &Arc<AtomicBool>) -> Factory {
    let fail = Arc::clone(fail);
    Arc::new(move |_: &Session, cwd: &str| {
        let opts = Options {
            cwd: cwd.to_owned(),
            ..Options::default()
        };
        let mut p = CliPlayer::new("codex", Box::new(GitBackend), opts)?;
        if fail.load(Ordering::SeqCst) {
            let start: StartFn = Arc::new(|argv, opts| {
                let proc: Arc<dyn CliProcess> = Arc::new(crate::runner::start_stream(argv, opts)?);
                Ok(Arc::new(UnconfirmedProcess(proc)) as Arc<dyn CliProcess>)
            });
            p.set_start(start);
        }
        Ok(Box::new(p) as Box<dyn Player>)
    })
}

/// Go: `TestRealCLIPlayerCleanupDecidesWhetherTheProjectIsBlocked`. The whole chain with
/// a real player and process: only the result of the final check is replaced.
#[test]
fn real_cli_player_cleanup_decides_whether_the_project_is_blocked() {
    let test = "real_cli_player_cleanup_decides_whether_the_project_is_blocked";
    if !have_git(test) {
        return;
    }
    let fail = Arc::new(AtomicBool::new(false));
    let factory = real_players(&fail);
    let with_factory = Arc::clone(&factory);
    let mut f = Fixture::with("real-cli", move |mut m| {
        m.factory = Some(with_factory);
        m
    });
    f.start("cleanup works");
    f.manager.wait(&f.sid);
    assert_eq!((f.status().as_str(), f.writer_locked()), ("idle", false));

    fail.store(true, Ordering::SeqCst);
    f.start("cleanup fails");
    f.manager.wait(&f.sid);
    assert_eq!(
        (f.status().as_str(), f.writer_locked()),
        ("cleanup_failed", true)
    );
    let pid = f.with_store(|st| st.session(&f.sid)).project_id;
    let other = f.with_store(|st| Ok(new_session(st, &pid, "claude")));
    assert!(is_conflict(&f.start_err(&other, &s("same folder"))));

    // The block must not depend on this process's memory or on the writer lock.
    f.manager.close();
    f.restart();
    let manager = Manager::new(
        Arc::clone(&f.store),
        Arc::clone(&f.hub),
        Some(factory),
        None,
    );
    f.manager = Arc::new(manager);
    assert!(is_conflict(&f.start_err(&other, &s("after restart"))));

    fail.store(false, Ordering::SeqCst);
    f.manager.cancel(&f.sid, true).unwrap();
    f.manager
        .start(&other, &s("after confirmation"), &[])
        .unwrap();
    f.manager.wait(&other);
}
