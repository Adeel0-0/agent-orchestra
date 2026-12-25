//! Verify, ported from Go's `internal/app/verify_cleanup_test.go`,
//! `verify_cleanup_unix_test.go` and the Verify test in `review_test.go`. Each test
//! names the Go test it matches.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use super::*;
use crate::app::manager::BLOCKED_LEASE_SECONDS;
use crate::app::manager::isolated::tests::{Review, worktree};
use crate::app::manager::review::tests::{conflict_text, request_text, writer};
use crate::app::manager::tests::Gate;
use crate::app::worktree::tests::write_file;
use crate::core::model;
use crate::players::Map;
use crate::store::Session;

fn set_command(f: &Review, command: &str) {
    write_file(
        &f.project.join("orchestra.json"),
        &format!(r#"{{"pipeline": {{"verify_command": "{command}"}}}}"#),
    );
}

/// Go's `verifyFixture`: a session with a verify command, whose runner the test controls.
fn fixture(name: &str, runner: Option<VerifyRunner>) -> Option<(Review, Session)> {
    let f = Review::with(name, |m| {
        if let Some(runner) = runner {
            m.run_verify = runner;
        }
    })?;
    set_command(&f, "git status --short");
    let session = f.isolated();
    Some((f, session))
}

/// Go's `f.verify`.
fn verify(f: &Review, sid: &str) {
    f.manager.verify(sid).unwrap();
    f.wait_jobs();
}

fn last_result(f: &Review, sid: &str) -> Map {
    f.events(sid, "verify.result").pop().unwrap()
}

fn text(m: &Map, key: &str) -> String {
    match m.get(key) {
        Some(Value::String(s)) => s.clone(),
        other => panic!("{key}: {other:?}"),
    }
}

/// A runner that says it started, then waits until `go` is set and succeeds.
fn gated(entered: &Arc<Gate>, go: &Arc<Gate>) -> VerifyRunner {
    let (entered, go) = (Arc::clone(entered), Arc::clone(go));
    Arc::new(move |_, _, _| {
        entered.set();
        go.wait_long();
        RunResult {
            success: true,
            ..RunResult::default()
        }
    })
}

/// Go: `TestVerifyRunsProjectCommandInSessionFolderAndPublishesResult`.
#[test]
fn verify_runs_project_command_in_session_folder_and_publishes_result() {
    let Some(f) = Review::new("verify_runs_project_command_in_session_folder") else {
        return;
    };
    let session = f.isolated();
    let sid = &session.id;
    let unset = "Set pipeline.verify_command in the project's orchestra.json to use Verify";
    assert_eq!(request_text(f.manager.verify(sid)), unset);
    set_command(&f, "  ");
    assert_eq!(request_text(f.manager.verify(sid)), unset);
    write_file(&f.project.join("orchestra.json"), "{");
    let err = request_text(f.manager.verify(sid));
    assert!(
        err.starts_with("orchestra.json could not be read: "),
        "{err}"
    );
    set_command(&f, "git status --short");
    write_file(&worktree(&session).join("marker.txt"), "only here\n");
    // The worktree's own orchestra.json never decides what runs.
    write_file(
        &worktree(&session).join("orchestra.json"),
        r#"{"pipeline": {"verify_command": "git not-a-command"}}"#,
    );
    verify(&f, sid);
    let result = last_result(&f, sid);
    assert_eq!(result.get("ok"), Some(&Value::Bool(true)), "{result:?}");
    assert_eq!(result.get("exit_code"), Some(&Value::Number(0.0)));
    assert_eq!(text(&result, "command"), "git status --short");
    assert!(text(&result, "output").contains("marker.txt"), "{result:?}");
    assert!(text(&result, "message").starts_with("Verification passed in "));
    assert_eq!(
        text(&f.events(sid, "verify.started")[0], "message"),
        "Verifying: git status --short"
    );

    set_command(&f, "git not-a-command");
    verify(&f, sid);
    let result = last_result(&f, sid);
    assert_eq!(result.get("ok"), Some(&Value::Bool(false)));
    assert!(
        text(&result, "message").starts_with("Verification failed (exit 1) in "),
        "{result:?}"
    );
    assert_eq!(f.status(sid), "idle");
    // Verify works for a plain (non-isolated) session too, in the project folder.
    let plain = f.plain();
    verify(&f, &plain.id);
    assert!(!writer(&f.project).is_locked());
    with_store(&f.store, |s| s.update_session_status(sid, "discarded")).unwrap();
    assert_eq!(
        conflict_text(f.manager.verify(sid)),
        "This session was already discarded"
    );
}

/// What Go passes the runner: the session's folder, the time limit, and the variable
/// that keeps cmd.exe from running a planted program in that folder.
#[test]
fn verify_gives_the_runner_its_folder_limit_and_environment() {
    type Seen = (String, String, BTreeMap<String, String>, Duration);
    let seen: Arc<std::sync::Mutex<Option<Seen>>> = Arc::default();
    let got = Arc::clone(&seen);
    let runner: VerifyRunner = Arc::new(move |folder, command, opts| {
        let all = (
            folder.to_owned(),
            command.to_owned(),
            opts.env.clone(),
            opts.timeout,
        );
        *got.lock().unwrap() = Some(all);
        RunResult::default()
    });
    let Some((f, session)) = fixture("verify_gives_the_runner_its_folder", Some(runner)) else {
        return;
    };
    verify(&f, &session.id);
    let env = BTreeMap::from([(
        "NoDefaultCurrentDirectoryInExePath".to_owned(),
        "1".to_owned(),
    )]);
    let want = (
        session.worktree.clone().unwrap(),
        "git status --short".to_owned(),
        env,
        Duration::from_secs(600),
    );
    assert_eq!(*seen.lock().unwrap(), Some(want));
}

/// Go: `TestVerifyThatCannotConfirmCleanupBlocksTheSession`.
#[test]
fn verify_that_cannot_confirm_cleanup_blocks_the_session() {
    let real = default_runner();
    let runner: VerifyRunner = Arc::new(move |folder, command, opts| RunResult {
        success: false,
        cleanup: Some(Unconfirmed::plain()), // as the runner reports it
        ..real(folder, command, opts)
    });
    let Some((mut f, session)) = fixture("verify_that_cannot_confirm_cleanup", Some(runner)) else {
        return;
    };
    let sid = &session.id;
    verify(&f, sid);
    let result = last_result(&f, sid);
    assert_eq!(result.get("ok"), Some(&Value::Bool(false)));
    assert!(
        text(&result, "message")
            .starts_with("Verification could not confirm that its processes stopped (exit 0) in "),
        "{result:?}"
    );
    assert_eq!(f.status(sid), "cleanup_failed");
    assert_eq!(
        text(&f.events(sid, "error")[0], "message"),
        "Verify cleanup failed; the folder is blocked until leftover processes are stopped and confirmed."
    );
    conflict_text(f.start(sid, "next turn"));
    conflict_text(f.manager.verify(sid));

    f.restart();
    conflict_text(f.start(sid, "next turn"));
    conflict_text(f.manager.verify(sid));
    f.manager.cancel(sid, true).unwrap();
    verify(&f, sid); // the real runner again
    assert_eq!(last_result(&f, sid).get("ok"), Some(&Value::Bool(true)));
    assert!(!f.blocked(sid));
}

/// Go: `TestCrashDuringVerifyKeepsTheFolderBlocked`.
#[test]
fn crash_during_verify_keeps_the_folder_blocked() {
    let (entered, go) = (Arc::<Gate>::default(), Arc::<Gate>::default());
    let runner = gated(&entered, &go);
    let Some((mut f, session)) = fixture("crash_during_verify", Some(runner)) else {
        return;
    };
    let sid = &session.id;
    f.manager.verify(sid).unwrap();
    entered.wait();
    assert!(f.blocked(sid), "not blocked while Verify runs");
    assert!(!f.manager.wait_jobs(Duration::from_millis(20)));
    let old = Arc::clone(&f.manager);
    f.restart(); // the old server can no longer save anything, as after a crash
    go.set();
    assert!(old.wait_jobs(Duration::from_secs(30)));
    assert_eq!(f.status(sid), "cleanup_failed");
    conflict_text(f.start(sid, "after the crash"));
}

/// Go: `TestVerifyThatCannotSaveItsCleanupRecordDoesNotRun`.
#[test]
fn verify_that_cannot_save_its_cleanup_record_does_not_run() {
    let ran = Arc::new(AtomicBool::new(false));
    let saw = Arc::clone(&ran);
    let runner: VerifyRunner = Arc::new(move |_, _, _| {
        saw.store(true, Ordering::SeqCst);
        RunResult::default()
    });
    let Some((f, session)) = fixture("verify_cannot_save_its_record", Some(runner)) else {
        return;
    };
    let sid = &session.id;
    f.sql("CREATE TRIGGER no_pending BEFORE INSERT ON cleanup_pending BEGIN SELECT RAISE(ABORT,'disk problem'); END");
    let err = f.manager.verify(sid).unwrap_err();
    assert!(matches!(err, ApiError::Internal(_)), "{err:?}");
    assert!(err.to_string().contains("disk problem"), "{err}");
    f.wait_jobs();
    assert!(!ran.load(Ordering::SeqCst), "Verify ran without a record");
    f.sql("DROP TRIGGER no_pending");
    // The folder was released: a turn can start.
    f.start(sid, "after the refused Verify").unwrap();
    f.finish_turn(sid);
}

/// Go: `TestVerifyCleanupThatCannotBeSavedKeepsTheBlock`.
#[test]
fn verify_cleanup_that_cannot_be_saved_keeps_the_block() {
    let Some((f, session)) = fixture("verify_cleanup_cannot_be_saved", None) else {
        return;
    };
    f.sql("CREATE TRIGGER keep_pending BEFORE DELETE ON cleanup_pending BEGIN SELECT RAISE(ABORT,'disk problem'); END");
    verify(&f, &session.id);
    assert!(f.blocked(&session.id), "unblocked although not saved");
    assert_eq!(f.status(&session.id), "cleanup_failed");
    conflict_text(f.start(&session.id, "next turn"));
}

/// Go: `TestConfirmIsRefusedWhileVerifyRuns`.
#[test]
fn confirm_is_refused_while_verify_runs() {
    let (entered, go) = (Arc::<Gate>::default(), Arc::<Gate>::default());
    let Some((f, session)) = fixture("confirm_refused", Some(gated(&entered, &go))) else {
        return;
    };
    let sid = &session.id;
    f.manager.verify(sid).unwrap();
    entered.wait();
    let want =
        "Verify or another review action is still running in this session. Wait for it to finish.";
    for confirm in [false, true] {
        assert_eq!(conflict_text(f.manager.cancel(sid, confirm)), want);
    }
    // `confirm_stopped` checks again itself, in case a confirmation got past `cancel`.
    assert_eq!(conflict_text(f.manager.confirm_stopped(sid)), want);
    assert!(f.blocked(sid), "unblocked while Verify was still running");
    go.set();
    f.wait_jobs();
    assert!(!f.blocked(sid), "still blocked after a clean Verify");
}

/// Go: `TestVerifyCleanupFailureKeepsTheWriterLock`.
#[test]
fn verify_cleanup_failure_keeps_the_writer_lock() {
    let runner: VerifyRunner = Arc::new(|_, _, _| RunResult {
        cleanup: Some(Unconfirmed::plain()),
        ..RunResult::default()
    });
    let Some((f, session)) = fixture("verify_keeps_the_writer_lock", Some(runner)) else {
        return;
    };
    let sid = &session.id;
    verify(&f, sid);
    let lock = writer(&worktree(&session));
    let current = lock.current_lock().unwrap();
    assert!(lock.is_locked());
    assert_eq!(current.get("task_id"), Some(&Value::String(sid.clone())));
    let left = model::lock_expires_at(&current) - model::now();
    assert!(
        left > BLOCKED_LEASE_SECONDS as f64 - 60.0,
        "the lease was not extended: {left} s left"
    );
    f.manager.cancel(sid, true).unwrap();
    assert!(!lock.is_locked(), "confirming did not release the lock");
    f.start(sid, "after confirming").unwrap();
    f.finish_turn(sid);
}

/// Rust only: Go would crash when its runner panics. Here the folder stays blocked and
/// the job ends, so shutdown doesn't wait for it.
#[test]
fn a_panicking_verify_keeps_the_folder_blocked() {
    let runner: VerifyRunner = Arc::new(|_, _, _| panic!("test panic"));
    let Some((f, session)) = fixture("a_panicking_verify", Some(runner)) else {
        return;
    };
    verify(&f, &session.id);
    let result = last_result(&f, &session.id);
    assert_eq!(text(&result, "output"), "panic: test panic");
    assert_eq!(result.get("exit_code"), Some(&Value::Number(-1.0)));
    assert_eq!(f.status(&session.id), "cleanup_failed");
    assert!(writer(&worktree(&session)).is_locked());
}

/// Rust only: without a thread for it, Verify is refused before it holds or saves
/// anything.
#[test]
fn a_verify_whose_thread_cannot_start_is_refused_cleanly() {
    fn refuse(_: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
        Err(std::io::Error::other("no threads"))
    }
    let Some(f) = Review::with("a_verify_without_a_thread", |m| m.spawn = refuse) else {
        return;
    };
    set_command(&f, "git status");
    let session = f.isolated();
    let err = f.manager.verify(&session.id).unwrap_err();
    assert!(matches!(err, ApiError::Internal(_)), "{err:?}");
    assert!(!f.blocked(&session.id));
    assert!(!writer(&worktree(&session)).is_locked());
    assert!(f.events(&session.id, "verify.started").is_empty());
}

/// Go: `TestVerifyStopsWhatItsCommandLeftRunning`. Windows ends leftovers when the Job
/// Object closes, so this needs a POSIX shell.
#[cfg(unix)]
#[test]
fn verify_stops_what_its_command_left_running() {
    let Some((f, session)) = fixture("verify_stops_leftovers", None) else {
        return;
    };
    set_command(&f, "sleep 60 & echo $! > leftover.pid");
    verify(&f, &session.id);
    let result = last_result(&f, &session.id);
    assert_eq!(result.get("ok"), Some(&Value::Bool(true)), "{result:?}");
    assert!(!f.blocked(&session.id));
    let raw = std::fs::read_to_string(worktree(&session).join("leftover.pid")).unwrap();
    let alive = std::process::Command::new("kill")
        .args(["-0", raw.trim()])
        .output()
        .unwrap();
    assert!(!alive.status.success(), "process {raw} survived Verify");
}

/// Durations read as Go's `%.1f`, and a cut output keeps its last 8 KiB, with each byte
/// of a split character as U+FFFD. Measured with Go 1.27.2.
#[test]
fn results_read_as_in_go() {
    let message = |success, exit_code, duration_seconds| {
        result_message(&RunResult {
            success,
            exit_code,
            duration_seconds,
            ..RunResult::default()
        })
    };
    for (seconds, want) in [
        (0.25, "0.2"),
        (0.35, "0.3"),
        (0.75, "0.8"),
        (0.05, "0.1"),
        (1.45, "1.4"),
        (0.15, "0.1"),
        (12.35, "12.3"),
        (2.5, "2.5"),
    ] {
        assert_eq!(
            message(true, 0, seconds),
            format!("Verification passed in {want}s")
        );
    }
    assert_eq!(
        message(false, 4_294_967_295, 1.0),
        "Verification failed (exit 4294967295) in 1.0s"
    );
    assert_eq!(output_tail(" out\n", "err\n\n"), "out\n\nerr");
    let exact = "x".repeat(VERIFY_OUTPUT_BYTES);
    assert_eq!(output_tail(&exact, ""), exact);
    let split = format!("\u{20ac}{}", "x".repeat(VERIFY_OUTPUT_BYTES - 2));
    let want = format!(
        "[earlier output cut]\n\u{fffd}\u{fffd}{}",
        "x".repeat(VERIFY_OUTPUT_BYTES - 2)
    );
    assert_eq!(output_tail(&split, ""), want);
}

/// Closing waits for a job but not forever (Go: `WaitJobs` with `jobsShutdownWait`).
#[test]
fn waiting_for_jobs_is_bounded() {
    let jobs = Arc::<super::super::jobs::Jobs>::default();
    let running = jobs.start();
    let begun = Instant::now();
    assert!(!jobs.wait(Duration::from_millis(30)));
    assert!(begun.elapsed() >= Duration::from_millis(30));
    drop(running);
    assert!(jobs.wait(Duration::ZERO));
}

/// Go: `TestCloseStopsVerify`.
#[test]
fn close_stops_verify() {
    let running = Arc::new(Gate::default());
    let started = Arc::clone(&running);
    let runner: VerifyRunner = Arc::new(move |_, _, opts| {
        started.set();
        assert!(opts.stop.wait(Duration::from_secs(20)), "not stopped");
        RunResult {
            exit_code: -1,
            ..RunResult::default()
        }
    });
    let Some((f, session)) = fixture("close_stops_verify", Some(runner)) else {
        return;
    };
    f.manager.verify(&session.id).unwrap();
    running.wait_long();
    f.manager.close();
    f.wait_jobs();
    assert!(!f.blocked(&session.id));
}
