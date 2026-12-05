//! Each test names the Go test in `internal/bus` (`lock_test.go`) it matches. Extra tests
//! check values printed by Go 1.27.2 on Windows.

use super::*;
use crate::core::bus::tests::TempDir;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Go's helper-process pattern (`TestMain` with `ORCHESTRA_LOCK_RACE_HELPER`): when this
/// variable is set, the test binary, started again with only [`race_worker`] selected,
/// acts as one racing agent instead of running tests.
const RACE_HELPER_ENV: &str = "ORCHESTRA_LOCK_RACE_HELPER";

/// Marks the worker's answer in what the test harness prints (it follows the harness's
/// "test ... " text on the same line).
const RESULT_PREFIX: &str = "RACE_RESULT: ";

/// Go: `TestMain` and `raceWorker`. Does nothing in a normal test run. In a helper
/// process it spins until a shared start time, tries to acquire, prints "won", "lost" or
/// "error: ..." after [`RESULT_PREFIX`], and exits.
#[test]
fn race_worker() {
    if std::env::var(RACE_HELPER_ENV).as_deref() != Ok("1") {
        return;
    }
    let dir = std::env::var("RACE_DIR").unwrap_or_default();
    let agent = std::env::var("RACE_AGENT").unwrap_or_default();
    let start: u128 = std::env::var("RACE_START_UNIX_NANO")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let answer = match LockManager::new(&dir) {
        Err(err) => format!("error: {err}"),
        Ok(locks) => {
            while unix_nanos() < start {}
            match locks.acquire("RACE", &agent, "", 1800, false) {
                Err(err) => format!("error: {err}"),
                Ok(true) => "won".to_owned(),
                Ok(false) => "lost".to_owned(),
            }
        }
    };
    println!("{RESULT_PREFIX}{answer}");
    std::process::exit(0);
}

fn unix_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// Go: `runRace`. Starts `workers` copies of this test binary that all try to take the
/// same lock at once; exactly one must win, and writer.lock must name it.
fn run_race(workers: usize) {
    let temp = TempDir::new();
    let dir = temp.join(".orchestra");
    // Leave time for every process to start before they all go at once.
    let start = unix_nanos() + Duration::from_millis(1500).as_nanos();
    let exe = std::env::current_exe().unwrap();
    let handles: Vec<_> = (0..workers)
        .map(|i| {
            let mut cmd = Command::new(&exe);
            cmd.args([
                "core::bus::lock::tests::race_worker",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(RACE_HELPER_ENV, "1")
            .env("RACE_DIR", &dir)
            .env("RACE_AGENT", format!("agent{i}"))
            .env("RACE_START_UNIX_NANO", start.to_string());
            std::thread::spawn(move || match cmd.output() {
                Err(err) => format!("error: {err}"),
                Ok(out) if !out.status.success() => format!("error: exit {}", out.status),
                Ok(out) => String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .find_map(|l| {
                        l.split_once(RESULT_PREFIX)
                            .map(|(_, r)| r.trim().to_owned())
                    })
                    .unwrap_or_else(|| "error: no result".to_owned()),
            })
        })
        .collect();
    let results: Vec<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();

    let winners: Vec<usize> = (0..workers).filter(|&i| results[i] == "won").collect();
    let errs = results.iter().filter(|r| r.starts_with("error")).count();
    assert!(
        winners.len() == 1 && errs == 0,
        "want exactly 1 winner and 0 errors, got winners={winners:?} errors={errs} results={results:?}"
    );
    let locks = LockManager::new(&dir).unwrap();
    let want = format!("agent{}", winners[0]);
    assert_eq!(
        locks
            .current_lock()
            .and_then(|l| l.get("agent_id").cloned()),
        Some(Value::String(want)),
        "writer.lock names the wrong agent"
    );
}

/// Go: `TestLockHasOneOwnerWhenProcessesRace`.
#[test]
fn lock_has_one_owner_when_processes_race() {
    run_race(8);
}

/// Go: `TestLockRaceStress`.
#[test]
fn lock_race_stress() {
    run_race(20);
}

fn agent_of(locks: &LockManager) -> Option<Value> {
    locks
        .current_lock()
        .and_then(|l| l.get("agent_id").cloned())
}

fn expires_at(locks: &LockManager) -> f64 {
    match locks
        .current_lock()
        .and_then(|l| l.get("expires_at").cloned())
    {
        Some(Value::Number(n)) => n,
        other => panic!("expires_at is {other:?}"),
    }
}

/// Go: `TestSingleWriterRules`.
#[test]
fn single_writer_rules() {
    let temp = TempDir::new();
    let locks = LockManager::new(&temp.0).unwrap();
    assert!(
        locks
            .acquire("TASK-1", "claude", "auth", 100, false)
            .unwrap(),
        "first acquire refused"
    );
    assert!(locks.is_locked(), "not locked after acquire");
    assert!(
        !locks.acquire("TASK-2", "codex", "", 100, false).unwrap(),
        "another agent acquired a held lock"
    );
    assert!(
        !locks.release("codex", false).unwrap(),
        "a non-owner released the lock"
    );
    assert!(
        locks.release("claude", false).unwrap() && !locks.is_locked(),
        "owner could not release"
    );
    assert!(
        locks.acquire("TASK-2", "codex", "", 100, false).unwrap()
            && agent_of(&locks) == Some(Value::String("codex".into())),
        "re-acquire after release failed"
    );
}

/// Go: `TestSameAgentRefreshesLeaseAndForceOverrides`.
#[test]
fn same_agent_refreshes_lease_and_force_overrides() {
    let temp = TempDir::new();
    let locks = LockManager::new(&temp.0).unwrap();
    let _ = locks.acquire("T", "claude", "", 10, false);
    let first = expires_at(&locks);
    std::thread::sleep(Duration::from_millis(20));
    assert!(
        locks.acquire("T", "claude", "", 1000, false).unwrap(),
        "same agent refused"
    );
    assert!(expires_at(&locks) > first, "lease not refreshed");
    assert!(
        locks.acquire("T2", "codex", "", 10, true).unwrap()
            && agent_of(&locks) == Some(Value::String("codex".into())),
        "force did not take the lock"
    );
}

/// Go: `TestExpiredLockCanBeTakenAndHeartbeatExtends`.
#[test]
fn expired_lock_can_be_taken_and_heartbeat_extends() {
    let temp = TempDir::new();
    let locks = LockManager::new(&temp.0).unwrap();
    let _ = locks.acquire("T", "claude", "", -1, false);
    assert!(!locks.is_locked(), "expired lock reported as locked");
    assert!(
        locks.acquire("T2", "codex", "", 100, false).unwrap(),
        "expired lock blocked a new writer"
    );
    assert!(
        !locks.heartbeat("claude", 100).unwrap(),
        "non-holder heartbeat succeeded"
    );
    assert!(
        locks.heartbeat("codex", 5000).unwrap(),
        "holder heartbeat failed"
    );
    let now = unix_nanos() / 1_000_000_000;
    assert!(
        expires_at(&locks) >= now as f64 + 4000.0,
        "heartbeat did not extend: {}",
        expires_at(&locks)
    );
}

/// Go: `TestCorruptOrMissingLockMeansUnlocked`.
#[test]
fn corrupt_or_missing_lock_means_unlocked() {
    let temp = TempDir::new();
    let locks = LockManager::new(&temp.0).unwrap();
    assert!(
        locks.current_lock().is_none() && !locks.is_locked(),
        "missing lock reported"
    );
    fs::write(&locks.lock_file, "{not json").unwrap();
    assert!(
        locks.current_lock().is_none() && !locks.is_locked(),
        "corrupt lock reported as held"
    );
    assert!(
        locks.release("", false).unwrap(),
        "release of a corrupt lock failed"
    );
}

/// Go 1.27.2: the text of writer.lock after `Acquire` (Python's key order, two-space
/// indent, `\u` escapes, no final newline) and after `Heartbeat` (the keys sorted, as Go
/// writes a map, and unknown keys kept).
#[test]
fn lock_file_text_matches_go() {
    let temp = TempDir::new();
    let locks = LockManager::new(&temp.0).unwrap();
    assert!(
        locks
            .acquire("T1", "claude", "auth \u{e9}", 100, false)
            .unwrap()
    );
    let lock = locks.current_lock().unwrap();
    let num = |key: &str| {
        let mut s = String::new();
        crate::gojson::encode_number(model::py_float(&lock[key]).unwrap(), &mut s).unwrap();
        s
    };
    let pid = std::process::id();
    assert_eq!(
        fs::read_to_string(&locks.lock_file).unwrap(),
        format!(
            "{{\n  \"task_id\": \"T1\",\n  \"agent_id\": \"claude\",\n  \"scope\": \"auth \\u00e9\",\n  \"claimed_at\": {},\n  \"expires_at\": {},\n  \"pid\": {pid}\n}}",
            num("claimed_at"),
            num("expires_at")
        )
    );
    assert_eq!(
        model::py_float(&lock["expires_at"]).unwrap()
            - model::py_float(&lock["claimed_at"]).unwrap(),
        100.0
    );

    fs::write(
        &locks.lock_file,
        r#"{"agent_id":"x","expires_at":"9e15","zeta":[1,2.5,{"b":null}],"alpha":"\u00e9"}"#,
    )
    .unwrap();
    assert!(locks.heartbeat("x", 10).unwrap());
    let mut exp = String::new();
    crate::gojson::encode_number(expires_at(&locks), &mut exp).unwrap();
    assert_eq!(
        fs::read_to_string(&locks.lock_file).unwrap(),
        format!(
            "{{\n  \"agent_id\": \"x\",\n  \"alpha\": \"\\u00e9\",\n  \"expires_at\": {exp},\n  \"zeta\": [\n    1,\n    2.5,\n    {{\n      \"b\": null\n    }}\n  ]\n}}"
        )
    );
    assert!(
        fs::read_dir(&locks.dir).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")),
        "a temporary file was left behind"
    );
}

/// Go 1.27.2: `agent_id` must be the same text, so a number never matches; a text
/// `expires_at` is read as a number; `null` and a lock without `expires_at` aren't held,
/// and releasing a `null` lock removes the file.
#[test]
fn lock_values_are_compared_like_go() {
    let temp = TempDir::new();
    let locks = LockManager::new(&temp.0).unwrap();
    let write = |text: &str| fs::write(&locks.lock_file, text).unwrap();

    write(r#"{"agent_id":"x","expires_at":"9e15"}"#);
    assert!(!locks.acquire("T", "y", "", 10, false).unwrap());
    write(r#"{"agent_id":5,"expires_at":9e15}"#);
    assert!(!locks.acquire("T", "5", "", 10, false).unwrap());
    write(r#"{"agent_id":5,"expires_at":9e15}"#);
    assert!(!locks.release("5", false).unwrap());
    write(r#"{"agent_id":"q","expires_at":"9e15"}"#);
    assert!(locks.is_locked());
    write("null");
    assert!(locks.current_lock().is_none() && !locks.is_locked());
    assert!(locks.release("zz", false).unwrap());
    assert!(!Path::new(&locks.lock_file).exists());
    write(r#"{"agent_id":"q"}"#);
    assert!(!locks.is_locked());
    assert!(locks.acquire("T", "y", "", 10, false).unwrap());
}

/// Go's `WithGuard`: a second holder waits until the first one's function returns, and
/// the function's error comes back.
#[test]
fn with_guard_holds_the_guard_lock() {
    let temp = TempDir::new();
    let locks = LockManager::new(&temp.0).unwrap();
    let (entered, wait_entered) = std::sync::mpsc::channel();
    let (finish, wait_finish) = std::sync::mpsc::channel::<()>();
    let holder = {
        let locks = locks.clone();
        std::thread::spawn(move || {
            locks.with_guard(|| {
                entered.send(()).unwrap();
                wait_finish.recv().unwrap();
                Err::<(), _>("stop")
            })
        })
    };
    wait_entered.recv().unwrap();
    let (taken, wait_taken) = std::sync::mpsc::channel();
    let second = {
        let locks = locks.clone();
        std::thread::spawn(move || {
            let r = locks.acquire("T", "a", "", 10, false);
            taken.send(()).unwrap();
            r
        })
    };
    assert!(
        wait_taken.recv_timeout(Duration::from_millis(500)).is_err(),
        "acquire ran while the guard was held"
    );
    finish.send(()).unwrap();
    let err = holder.join().unwrap().unwrap_err();
    assert_eq!(err.to_string(), "stop");
    assert!(second.join().unwrap().unwrap());
}

/// Go: `withGuard` opens the guard file without creating the folder, so a folder removed
/// after `NewLockManager` is an `open <guard>: …` error.
#[test]
fn a_removed_folder_is_an_open_error_like_go() {
    let temp = TempDir::new();
    let locks = LockManager::new(&temp.join(".orchestra")).unwrap();
    fs::remove_dir_all(&locks.dir).unwrap();
    let err = locks.acquire("T", "a", "", 10, false).unwrap_err();
    let text = err.to_string();
    assert!(
        text.starts_with(&format!("open {}: ", locks.guard_file)),
        "{text}"
    );
    assert!(!Path::new(&locks.dir).exists());
}
