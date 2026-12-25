//! Go: `internal/daemon/hardening_test.go` (Go fix 2026-12-08, PR #41): one daemon per
//! workspace, a bad cursor starts at the end of the log, a log that shrinks doesn't
//! replay old handoffs, and the cursor's temporary file never follows a planted link.
//! Each test names the Go test it matches.

use super::*;
use std::thread::JoinHandle;

/// Go: `startWait`.
const START_WAIT: Duration = Duration::from_secs(10);

/// Go: `lockFreeWait`, how long a test waits for the OS to free a dead holder's lock.
const LOCK_FREE_WAIT: Duration = Duration::from_secs(5);

/// The helper test that runs a daemon on the current folder until it is killed (Go's
/// `hold-daemon-lock` mode).
const HOLD_DAEMON_LOCK: &str = "daemon::tests::hardening_tests::helper_hold_daemon_lock";

/// Go: `waitFor`. Polls `cond` until it holds or [`START_WAIT`] passes.
fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + START_WAIT;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Go: `exists` (`os.Lstat` works).
fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Go: `eventsOf`, for a daemon that runs on another thread.
fn events_in(bus: &EventBus, t: EventType) -> Vec<AgentEvent> {
    bus.read_events(0.0, 1000)
        .into_iter()
        .filter(|e| e.event_type == t)
        .collect()
}

/// A daemon whose `start` runs on another thread (Go: `startInBackground`).
struct Background {
    stop: StopSignal,
    thread: Option<JoinHandle<Result<Daemon, DaemonError>>>,
    bus: EventBus,
    locks: LockManager,
}

impl Background {
    /// Runs `d.start` until [`Background::finish`] and waits until it has saved its
    /// cursor (the first thing `start` writes).
    fn start(mut d: Daemon) -> Self {
        let cursor = PathBuf::from(&d.cursor_file);
        let stop = StopSignal::new();
        let signal = stop.clone();
        let (bus, locks) = (d.bus.clone(), d.locks.clone());
        let thread = std::thread::spawn(move || {
            d.start(&signal, Duration::from_millis(20))?;
            Ok(d)
        });
        let bg = Self {
            stop,
            thread: Some(thread),
            bus,
            locks,
        };
        wait_for("the first daemon to save its cursor", || {
            assert!(!bg.has_stopped(), "first daemon stopped early");
            exists(&cursor)
        });
        bg
    }

    fn has_stopped(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Stops the daemon and checks that it ended without an error.
    fn finish(&mut self) -> Daemon {
        self.stop.stop();
        let thread = self.thread.take().expect("finished twice");
        match thread.join() {
            Ok(Ok(d)) => d,
            Ok(Err(err)) => panic!("first daemon: {err}"),
            Err(_) => panic!("first daemon panicked"),
        }
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        self.stop.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Go: `context.WithTimeout(ctx, startWait)`. A stop signal given after `wait`, so a
/// `start` that wrongly runs ends the test instead of hanging it.
fn stop_after(wait: Duration) -> StopSignal {
    let stop = StopSignal::new();
    let later = stop.clone();
    std::thread::spawn(move || {
        std::thread::sleep(wait);
        later.stop();
    });
    stop
}

/// Go: `startOnce`. `start` with a stop already given takes the lock, saves the cursor,
/// ticks once and returns.
pub(super) fn start_once(d: &mut Daemon) -> Result<(), DaemonError> {
    let stop = StopSignal::new();
    stop.stop();
    let started = d.start(&stop, Duration::from_secs(3600));
    // The tests go on with `tick`, as if it were still running.
    d.stop = StopSignal::new();
    started
}

/// Go: `TestSecondDaemonOnTheSameWorkspaceIsRefused`.
#[test]
fn second_daemon_on_the_same_workspace_is_refused() {
    let _serial = serial();
    let f = new_repo();
    let mut first = Background::start(f.daemon(LOCK_HELD));

    let mut second = f.daemon(LOCK_HELD);
    let began = Instant::now();
    let stop = stop_after(START_WAIT);
    let err = second
        .start(&stop, Duration::from_millis(20))
        .expect_err("a second daemon started");
    assert!(matches!(err, DaemonError::Running), "{err:?}");
    assert_eq!(
        err.to_string(),
        "Another Orchestra daemon is already running in this workspace."
    );
    assert!(
        began.elapsed() < START_WAIT / 2,
        "second start did not fail right away"
    );

    // The first daemon keeps running and still ships a handoff exactly once.
    assert!(!first.has_stopped(), "first daemon stopped");
    f.agent_finishes(&second, "complete");
    wait_for("the first daemon to run the pipeline", || {
        events_in(&first.bus, EventType::VerificationResult).len() == 1 && !first.locks.is_locked()
    });
    let first = first.finish();
    assert_eq!(
        events_of(&first, EventType::VerificationStarted).len(),
        1,
        "verification ran more than once"
    );

    // Once the first daemon stops, the lock is free again. The first daemon already
    // saved `daemon_cursor.json`, so `Background::start`'s wait for that file returns at
    // once, as Go's `startInBackground` does here: what proves the lock was free is
    // `finish`, which fails if the third `start` returned `Running`.
    let mut third = Background::start(f.daemon(LOCK_HELD));
    third.finish();
}

/// Go: `TestTickDoesNotTakeTheDaemonLock`.
#[test]
fn tick_does_not_take_the_daemon_lock() {
    let _serial = serial();
    let f = new_repo();
    let _first = Background::start(f.daemon(LOCK_HELD));
    let mut other = f.daemon(LOCK_HELD);
    other.tick().expect("tick beside a running daemon");
}

/// Go: `holdDaemonLockHelper`, the `hold-daemon-lock` mode of `TestMain`. In a child
/// process it starts a daemon on the current folder and blocks until it is killed. Does
/// nothing in a normal test run.
#[test]
fn helper_hold_daemon_lock() {
    if !std::env::args().any(|arg| arg == HOLD_DAEMON_LOCK) {
        return;
    }
    let cfg = Config {
        workspace_root: ".".to_owned(),
        ..Config::default()
    };
    let mut d = match Daemon::new(cfg) {
        Ok(d) => d,
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(2);
        }
    };
    if let Err(err) = d.start(&StopSignal::new(), Duration::from_secs(3600)) {
        eprintln!("{err}");
        std::process::exit(3);
    }
    std::process::exit(4);
}

/// A child process that is killed if the test fails before it does.
struct KillOnDrop(std::process::Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Go: `TestDaemonLockIsFreedWhenTheHolderDies`.
#[test]
fn daemon_lock_is_freed_when_the_holder_dies() {
    let _serial = serial();
    let f = new_repo();
    let mut child = KillOnDrop(
        std::process::Command::new(std::env::current_exe().unwrap())
            // `--nocapture`, so the helper's own messages reach its stderr.
            .args([
                HOLD_DAEMON_LOCK,
                "--exact",
                "--test-threads=1",
                "--nocapture",
            ])
            .current_dir(&f.repo)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let cursor = f.repo.join(".orchestra").join("daemon_cursor.json");
    wait_for("the child daemon to start", || {
        if let Ok(Some(status)) = child.0.try_wait() {
            let mut text = String::new();
            if let Some(mut err) = child.0.stderr.take() {
                let _ = std::io::Read::read_to_string(&mut err, &mut text);
            }
            panic!("child daemon exited: {status}\n{text}");
        }
        exists(&cursor)
    });

    let mut second = f.daemon(LOCK_HELD);
    let result = second.start(&stop_after(START_WAIT), Duration::from_millis(20));
    assert!(
        matches!(result, Err(DaemonError::Running)),
        "start beside a live child daemon = {result:?}"
    );
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    // Windows can free the lock a little after the process ends: retry briefly.
    let mut after = f.daemon(LOCK_HELD);
    let deadline = Instant::now() + LOCK_FREE_WAIT;
    loop {
        match start_once(&mut after) {
            Ok(()) => break,
            Err(DaemonError::Running) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(err) => panic!("start after the holder died = {err}"),
        }
    }
}

/// Go: `TestLogThatShrinksWhileRunningDoesNotReplayOldHandoffs`.
#[test]
fn log_that_shrinks_while_running_does_not_replay_old_handoffs() {
    let _serial = serial();
    let f = new_repo();
    let mut d = f.daemon(LOCK_HELD);
    f.agent_finishes(&d, "complete");
    tick(&mut d);
    assert_eq!(
        events_of(&d, EventType::VerificationStarted).len(),
        1,
        "first handoff"
    );
    // The log is rotated: it now holds only the old handoff and is shorter than the
    // cursor.
    let data = std::fs::read_to_string(&d.bus.events_file).unwrap();
    let handoff = data
        .split_inclusive('\n')
        .rfind(|line| line.contains(EventType::HandoffRequest.as_str()))
        .unwrap_or_default()
        .to_owned();
    assert!(
        !handoff.is_empty() && i64::try_from(handoff.len()).unwrap() < d.cursor,
        "bad fixture: handoff {} bytes, cursor {}",
        handoff.len(),
        d.cursor
    );
    std::fs::write(&d.bus.events_file, &handoff).unwrap();
    tick(&mut d);
    assert!(
        events_of(&d, EventType::VerificationStarted).is_empty(),
        "the old handoff ran again after the log shrank"
    );
    assert_eq!(d.cursor, d.bus.end_offset(), "cursor, want the new end");
    f.agent_finishes(&d, "complete");
    tick(&mut d);
    assert_eq!(
        events_of(&d, EventType::VerificationStarted).len(),
        1,
        "new handoff after the shrink"
    );
}

/// Go: `TestDaemonBuiltWhileAnotherRanReloadsTheCursor`.
#[test]
fn daemon_built_while_another_ran_reloads_the_cursor() {
    let _serial = serial();
    let f = new_repo();
    let mut first = Background::start(f.daemon(LOCK_HELD));
    let mut late = f.daemon(LOCK_HELD); // reads the cursor while first runs
    f.agent_finishes(&late, "complete");
    wait_for("the first daemon to run the pipeline", || {
        events_in(&first.bus, EventType::VerificationResult).len() == 1 && !first.locks.is_locked()
    });
    first.finish();
    start_once(&mut late).unwrap();
    assert_eq!(
        events_of(&late, EventType::VerificationStarted).len(),
        1,
        "the handoff ran more than once"
    );
    assert_eq!(late.cursor, late.bus.end_offset());
}

/// Go: `TestCursorThatIsNotASmallRegularFileStartsAtTheEnd`.
#[test]
fn cursor_that_is_not_a_small_regular_file_starts_at_the_end() {
    let _serial = serial();
    let f = new_repo();
    let setup = f.daemon(LOCK_HELD);
    f.agent_finishes(&setup, "complete");
    let end = setup.bus.end_offset();

    // Valid JSON for offset 0, padded past the 64 KiB read limit.
    let big = format!("{{\"offset\": 0{}}}", " ".repeat(70 * 1024));
    std::fs::write(&setup.cursor_file, big).unwrap();
    assert_eq!(f.daemon(LOCK_HELD).cursor, end, "oversized cursor");
    // Just under the limit still loads.
    let fits = format!("{{\"offset\": 0{}}}", " ".repeat(60 * 1024));
    std::fs::write(&setup.cursor_file, fits).unwrap();
    assert_eq!(f.daemon(LOCK_HELD).cursor, 0, "cursor under the limit");
    // Exactly at the limit loads; one byte more doesn't.
    let at = |len: usize| format!("{{\"offset\": 0{}}}", " ".repeat(len - 13));
    std::fs::write(&setup.cursor_file, at(64 * 1024)).unwrap();
    assert_eq!(f.daemon(LOCK_HELD).cursor, 0, "cursor of exactly 64 KiB");
    std::fs::write(&setup.cursor_file, at(64 * 1024 + 1)).unwrap();
    assert_eq!(f.daemon(LOCK_HELD).cursor, end, "cursor one byte too long");

    std::fs::remove_file(&setup.cursor_file).unwrap();
    std::fs::create_dir(&setup.cursor_file).unwrap();
    assert_eq!(f.daemon(LOCK_HELD).cursor, end, "folder cursor");
}

/// Go: `symlinkOrSkip`. Returns false, after saying why, when Windows refuses to make a
/// symbolic link without a privilege; the test then stops, as Go's `t.Skip` does.
fn symlink_or_skip(target: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    {
        if let Err(err) = std::os::windows::fs::symlink_file(target, link) {
            eprintln!("skipped: symlinks need a privilege here: {err}");
            return false;
        }
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    true
}

/// Go: `TestCursorSymlinkStartsAtTheEnd`.
#[test]
fn cursor_symlink_starts_at_the_end() {
    let _serial = serial();
    let f = new_repo();
    let setup = f.daemon(LOCK_HELD);
    f.agent_finishes(&setup, "complete");
    let end = setup.bus.end_offset();
    let outside = TempDir::new();
    let target = outside.0.join("cursor.json");
    std::fs::write(&target, r#"{"offset": 0}"#).unwrap();
    if !symlink_or_skip(&target, Path::new(&setup.cursor_file)) {
        return;
    }
    assert_eq!(f.daemon(LOCK_HELD).cursor, end, "symlinked cursor");
}

/// Go: `TestBadCursorStartsAtTheEndOfTheLog`.
#[test]
fn bad_cursor_starts_at_the_end_of_the_log() {
    let _serial = serial();
    let cases = [
        r#"{"offset": -1}"#,
        r#"{"offset": -40}"#,
        r#"{"offset": -1e12}"#,
        r#"{"offset": -1e18}"#,
        r#"{"offset": 1e300}"#,
        r#"{"offset": -1e300}"#,
        r#"{"Offset": -1}"#,              // keys match in any case
        r#"{"offset": 0, "OFFSET": -5}"#, // the last key wins
        r#"{"offset": 9223372036854775807}"#,
        r#"{"offset": END+1}"#, // past the end of the log
        r#"{"offset": END+100000}"#,
        r#"{"offset": 1e15}"#,
    ];
    for case in cases {
        let f = new_repo();
        let setup = f.daemon(LOCK_HELD);
        f.agent_finishes(&setup, "complete"); // an old handoff that must not run
        let end = setup.bus.end_offset();
        let text = case
            .replace("END+100000", &(end + 100_000).to_string())
            .replace("END+1", &(end + 1).to_string());
        std::fs::write(&setup.cursor_file, text).unwrap();

        let mut d = f.daemon(LOCK_HELD);
        assert_eq!(d.cursor, end, "{case}: cursor, want the end of the log");
        tick(&mut d);
        assert!(
            events_of(&d, EventType::VerificationStarted).is_empty(),
            "{case}: an old handoff ran"
        );
        // A new handoff after the bad cursor still runs once.
        f.agent_finishes(&d, "complete");
        tick(&mut d);
        assert_eq!(
            events_of(&d, EventType::VerificationStarted).len(),
            1,
            "{case}: new handoff"
        );
    }
}

/// Go: `TestGoodCursorQuirksAreKept`.
#[test]
fn good_cursor_quirks_are_kept() {
    let _serial = serial();
    let f = new_repo();
    let setup = f.daemon(LOCK_HELD);
    f.agent_finishes(&setup, "complete");
    let end = setup.bus.end_offset();
    let at_end = format!(r#"{{"offset": {end}}}"#);
    let cases: [(&str, i64); 10] = [
        (r#"{"offset": 0}"#, 0),
        (r#"{"OFFSET": 0}"#, 0),
        (r#"{"offset": -5, "Offset": 0}"#, 0), // last key wins
        (r#"{"offset": 0, "offset": null}"#, end), // null resets
        (r#"{"offset": "0"}"#, end),           // wrong type
        (r#"{"offset": 0.9}"#, 0),             // truncated, as before
        (r#"{"offset": -0.5}"#, 0),            // truncates to 0, which is not negative
        ("[]", end),
        ("not json", end),
        (&at_end, end),
    ];
    for (text, want) in cases {
        std::fs::write(&setup.cursor_file, text).unwrap();
        assert_eq!(f.daemon(LOCK_HELD).cursor, want, "{text}");
    }
}

/// Go: `plantedTarget`. A file outside `.orchestra` that a planted link points at.
fn planted_target(dir: &TempDir) -> PathBuf {
    let target = dir.0.join("outside.txt");
    std::fs::write(&target, "do not touch").unwrap();
    target
}

/// Go: `checkCursorSaved`.
fn check_cursor_saved(d: &Daemon, tmp: &Path) {
    let data = std::fs::read_to_string(&d.cursor_file).unwrap();
    assert_eq!(data, format!("{{\"offset\": {}}}", d.cursor), "cursor file");
    let info = std::fs::symlink_metadata(&d.cursor_file).unwrap();
    assert!(info.is_file(), "cursor file is not a regular file");
    assert!(!exists(tmp), "temp file left behind");
}

/// The cursor's temporary file.
fn cursor_tmp(d: &Daemon) -> PathBuf {
    Path::new(&d.dir).join("daemon_cursor.tmp")
}

/// Go: `TestCursorTempFileDoesNotFollowASymlink`.
#[test]
fn cursor_temp_file_does_not_follow_a_symlink() {
    let _serial = serial();
    let f = new_repo();
    let d = f.daemon(LOCK_HELD);
    let tmp = cursor_tmp(&d);
    let outside = TempDir::new();
    let target = planted_target(&outside);
    if !symlink_or_skip(&target, &tmp) {
        return;
    }
    d.save_cursor().unwrap();
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "do not touch",
        "outside file changed"
    );
    check_cursor_saved(&d, &tmp);
}

/// Go: `TestCursorTempFileDoesNotFollowADanglingSymlink`.
#[test]
fn cursor_temp_file_does_not_follow_a_dangling_symlink() {
    let _serial = serial();
    let f = new_repo();
    let d = f.daemon(LOCK_HELD);
    let tmp = cursor_tmp(&d);
    let outside = TempDir::new();
    let target = outside.0.join("created.txt");
    if !symlink_or_skip(&target, &tmp) {
        return;
    }
    d.save_cursor().unwrap();
    assert!(
        !exists(&target),
        "the write created a file outside .orchestra"
    );
    check_cursor_saved(&d, &tmp);
}

/// Go: `TestCursorTempFileDoesNotWriteThroughAHardLink`.
#[test]
fn cursor_temp_file_does_not_write_through_a_hard_link() {
    let _serial = serial();
    let f = new_repo();
    let d = f.daemon(LOCK_HELD);
    let tmp = cursor_tmp(&d);
    let outside = TempDir::new();
    let target = planted_target(&outside);
    if let Err(err) = std::fs::hard_link(&target, &tmp) {
        eprintln!("skipped: hard links not available here (different volumes?): {err}");
        return;
    }
    d.save_cursor().unwrap();
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "do not touch",
        "outside file changed"
    );
    check_cursor_saved(&d, &tmp);
}
