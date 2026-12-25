//! Each test names the Go test in `internal/daemon` (`daemon_test.go`) it matches. Tests
//! without a Go counterpart check details measured from Go 1.27.2.
//!
//! The verify commands run this test binary again with one helper test selected (Go's
//! `TestMain` helper modes), through the shell like real pipelines.

use super::*;
use crate::core::model::{AgentEvent, EventType, State};
use crate::core::pyjson;
use crate::gojson::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

static NEXT: AtomicUsize = AtomicUsize::new(0);
static SERIAL: Mutex<()> = Mutex::new(());

/// Runs the daemon tests one at a time, as Go's tests in one package run: each starts
/// git and the test binary many times.
pub(super) fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A new empty temporary folder, removed when the test ends (Go: `t.TempDir`).
pub(super) struct TempDir(pub(super) PathBuf);

impl TempDir {
    pub(super) fn new() -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("orchestra-daemon-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Go: `git`. Runs git in `dir` and returns its trimmed output; fails the test on error.
pub(super) fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "git {args:?}: {text}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// The helper test that passes only while the daemon holds the writer lock (Go's
/// `verify-lock-held` mode).
pub(super) const LOCK_HELD: &str = "daemon::tests::helper_verify_lock_held";
/// The helper test that always fails (Go's `verify-fails` mode).
pub(super) const FAILS: &str = "daemon::tests::helper_verify_fails";

/// The helper test that says it started and never ends (Go's `verify-hangs` mode).
pub(super) const HANGS: &str = "daemon::tests::helper_verify_hangs";

/// Whether this process was started to play `helper`.
fn playing(helper: &str) -> bool {
    std::env::args().any(|arg| arg == helper)
}

/// Go: `TestMain`, mode `verify-lock-held`. Does nothing in a normal test run.
#[test]
fn helper_verify_lock_held() {
    if !playing(LOCK_HELD) {
        return;
    }
    let held = std::fs::read(Path::new(".orchestra").join("writer.lock"))
        .ok()
        .and_then(|data| crate::gojson::decode(&data).ok())
        .and_then(Value::into_object)
        .is_some_and(|lock| lock.get("agent_id") == Some(&Value::String("orchestra".into())));
    std::process::exit(i32::from(!held));
}

/// Go: `TestMain`, mode `verify-fails`. Does nothing in a normal test run.
#[test]
fn helper_verify_fails() {
    if playing(FAILS) {
        std::process::exit(1);
    }
}

/// Go: `TestMain`, mode `verify-hangs`. Does nothing in a normal test run.
#[test]
fn helper_verify_hangs() {
    if playing(HANGS) {
        std::fs::write("verify.started", "").unwrap();
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// A verify command that runs `helper` (Go: `"<os.Args[0]>" -test.run=NONE`).
fn verify_command(helper: &str) -> String {
    let exe = std::env::current_exe().unwrap();
    format!(
        "\"{}\" {helper} --exact --test-threads=1",
        exe.to_str().unwrap()
    )
}

/// Go: `repoFixture`.
pub(super) struct Repo {
    _tmp: TempDir,
    pub(super) repo: PathBuf,
    pub(super) base_sha: String,
}

/// Go: `newRepo`. A throwaway repo on main with one commit; `.orchestra/` is ignored.
pub(super) fn new_repo() -> Repo {
    let tmp = TempDir::new();
    let repo = tmp.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.email", "test@example.com"]);
    git(&repo, &["config", "user.name", "test"]);
    std::fs::write(repo.join(".gitignore"), ".orchestra/\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    let base_sha = git(&repo, &["rev-parse", "HEAD"]);
    Repo {
        _tmp: tmp,
        repo,
        base_sha,
    }
}

impl Repo {
    pub(super) fn head(&self) -> String {
        git(&self.repo, &["rev-parse", "HEAD"])
    }

    pub(super) fn root(&self) -> &str {
        self.repo.to_str().unwrap()
    }

    /// Go: `daemon`.
    pub(super) fn daemon(&self, helper: &str) -> Daemon {
        let mut cfg = Config {
            workspace_root: self.root().to_owned(),
            ..Config::default()
        };
        cfg.git.auto_push = false;
        cfg.pipeline.verify_command = Some(verify_command(helper));
        Daemon::new(cfg).unwrap()
    }

    /// Go: `agentFinishes`. Edit, claim, release with a status.
    pub(super) fn agent_finishes(&self, d: &Daemon, status: &str) {
        std::fs::write(self.repo.join("feature.py"), "def feature(): ...\n").unwrap();
        assert!(claim(&d.locks, &d.bus, "TASK-1", "claude", "", 1800, false).unwrap());
        let git = &mut d.git.clone();
        let res = release(&d.locks, &d.bus, "claude", status, "", false, Some(git)).unwrap();
        assert!(res.released, "{res:?}");
    }
}

/// Go: `eventsOf`.
pub(super) fn events_of(d: &Daemon, t: EventType) -> Vec<AgentEvent> {
    d.bus
        .read_events(0.0, 1000)
        .into_iter()
        .filter(|e| e.event_type == t)
        .collect()
}

/// Go: `tick`.
pub(super) fn tick(d: &mut Daemon) {
    d.tick().unwrap();
}

fn text(v: &str) -> Value {
    Value::String(v.to_owned())
}

/// Go: `TestDirtyTreeWithoutHandoffRunsNothing`.
#[test]
fn dirty_tree_without_handoff_runs_nothing() {
    let _serial = serial();
    let f = new_repo();
    let mut d = f.daemon(LOCK_HELD);
    std::fs::write(f.repo.join("wip.py"), "x = 1\n").unwrap();
    tick(&mut d);
    tick(&mut d);
    assert!(events_of(&d, EventType::VerificationStarted).is_empty());
    assert_eq!(f.head(), f.base_sha);
    assert_eq!(d.state, State::ReadyNeedsVerify);
}

/// Go: `TestPausedHandoffIsNeverCommitted`.
#[test]
fn paused_handoff_is_never_committed() {
    let _serial = serial();
    let f = new_repo();
    let mut d = f.daemon(LOCK_HELD);
    f.agent_finishes(&d, "paused");
    tick(&mut d);
    assert!(events_of(&d, EventType::VerificationStarted).is_empty());
    assert_eq!(f.head(), f.base_sha);
    assert_eq!(d.state, State::PausedCheckpoint);
    let skipped: Vec<_> = events_of(&d, EventType::CustomEvent)
        .into_iter()
        .filter(|e| {
            let p = &e.payload;
            p.get("action") == Some(&text("handoff_skipped"))
                && p.get("reason") == Some(&text("policy"))
                && p.get("task_id") == Some(&text("TASK-1"))
                && p.get("status") == Some(&text("paused"))
        })
        .collect();
    assert_eq!(skipped.len(), 1, "handoff_skipped event missing");
    // The payload has exactly Go's keys, and the source is the daemon.
    assert_eq!(skipped[0].payload.len(), 4);
    assert_eq!(skipped[0].source_agent, "orchestra");
}

/// Go: `TestShippableHandoffRunsPipelineOnceUnderDaemonLock`.
#[test]
fn shippable_handoff_runs_pipeline_once_under_daemon_lock() {
    let _serial = serial();
    let f = new_repo();
    let mut d = f.daemon(LOCK_HELD);
    let calls: Arc<Mutex<Vec<(HandoffPayload, Map)>>> = Arc::default();
    let seen = Arc::clone(&calls);
    d.should_ship = Box::new(move |h, lock| {
        seen.lock().unwrap().push((h.clone(), lock.clone()));
        policy::should_ship(h, lock)
    });
    f.agent_finishes(&d, "complete");
    tick(&mut d);
    tick(&mut d);

    let calls = calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1, "policy calls {calls:?}");
    let (h, lock) = &calls[0];
    assert_eq!(
        (h.task_id.as_str(), h.agent_id.as_str(), h.status.as_str()),
        ("TASK-1", "claude", "complete")
    );
    assert_eq!(lock.get("agent_id"), Some(&text("claude")), "released_lock");
    assert_eq!(events_of(&d, EventType::VerificationStarted).len(), 1);
    let results = events_of(&d, EventType::VerificationResult);
    assert_eq!(results.len(), 1);
    assert_eq!(
        results[0].payload.get("success"),
        Some(&Value::Bool(true)),
        "verify did not see the orchestra lock: {results:?}"
    );
    assert_ne!(f.head(), f.base_sha, "handoff was not committed");
    assert!(git(&f.repo, &["show", "--name-only", "--format=", "HEAD"]).contains("feature.py"));
    assert!(!d.locks.is_locked(), "daemon kept the writer lock");
    // Go's payloads, word for word.
    let started = events_of(&d, EventType::VerificationStarted);
    assert_eq!(
        started[0].payload,
        Map::from([(
            "command".to_owned(),
            text(d.config.pipeline.verify_command.as_deref().unwrap())
        )])
    );
    let committed = events_of(&d, EventType::GitCommitted);
    assert_eq!(committed.len(), 1);
    assert_eq!(
        committed[0].payload,
        Map::from([(
            "commit_message".to_owned(),
            text(
                "chore(orchestra): automated multi-agent handoff sync\n\nVerified by Agent Orchestra pipeline."
            )
        )])
    );
    let synced = events_of(&d, EventType::GitSynced);
    assert_eq!(synced.len(), 1);
    assert_eq!(
        synced[0].payload,
        Map::from([
            ("main_branch".to_owned(), text("main")),
            ("synced_branches".to_owned(), Value::Array(Vec::new())),
            ("pushed".to_owned(), Value::Bool(false)),
        ])
    );
    assert_eq!(d.state, State::IdleClean);
}

/// Go: `TestFailedVerificationIsNotRetriedEveryTick`.
#[test]
fn failed_verification_is_not_retried_every_tick() {
    let _serial = serial();
    let f = new_repo();
    let mut d = f.daemon(FAILS);
    f.agent_finishes(&d, "complete");
    for _ in 0..3 {
        tick(&mut d);
    }
    assert_eq!(events_of(&d, EventType::VerificationStarted).len(), 1);
    assert_eq!(d.state, State::Error);
    assert_eq!(f.head(), f.base_sha);
}

/// Go: `TestOnErrorCommandRunsOnce`.
#[test]
fn on_error_command_runs_once() {
    let _serial = serial();
    let f = new_repo();
    let mut d = f.daemon(FAILS);
    let tmp = TempDir::new();
    let marker = tmp.0.join("errors.txt");
    d.config.pipeline.on_error_command = Some(format!("echo x>>\"{}\"", marker.display()));
    f.agent_finishes(&d, "complete");
    for _ in 0..3 {
        tick(&mut d);
    }
    let data = std::fs::read_to_string(&marker).unwrap_or_default();
    assert_eq!(data.matches('x').count(), 1, "on_error_command runs");
}

/// Go: `TestHandoffSkippedWhenAnotherWriterClaimedFirst`.
#[test]
fn handoff_skipped_when_another_writer_claimed_first() {
    let _serial = serial();
    let f = new_repo();
    let mut d = f.daemon(LOCK_HELD);
    f.agent_finishes(&d, "complete");
    claim(&d.locks, &d.bus, "TASK-2", "codex", "", 1800, false).unwrap();
    tick(&mut d);
    assert!(events_of(&d, EventType::VerificationStarted).is_empty());
    assert_eq!(f.head(), f.base_sha);
    assert_eq!(
        d.locks
            .current_lock()
            .and_then(|l| l.get("agent_id").cloned()),
        Some(text("codex")),
        "pipeline ran over another writer"
    );
    let skipped = events_of(&d, EventType::CustomEvent)
        .into_iter()
        .filter(|e| e.payload.get("reason") == Some(&text("writer_active")))
        .count();
    assert_eq!(skipped, 1, "writer_active skip not emitted once");
}

/// Go: `TestFirstStartDoesNotReplayOldHandoffs`.
#[test]
fn first_start_does_not_replay_old_handoffs() {
    let _serial = serial();
    let f = new_repo();
    let setup = f.daemon(LOCK_HELD);
    f.agent_finishes(&setup, "complete");
    let mut d = f.daemon(LOCK_HELD); // no cursor file yet: starts at the end
    tick(&mut d);
    assert!(
        events_of(&d, EventType::VerificationStarted).is_empty(),
        "old handoff replayed on first start"
    );
}

/// Go: `TestHandoffSentWhileDaemonDownRunsOnRestart`.
#[test]
fn handoff_sent_while_daemon_down_runs_on_restart() {
    let _serial = serial();
    let f = new_repo();
    f.daemon(LOCK_HELD).save_cursor().unwrap(); // what Start records before its loop
    f.agent_finishes(&f.daemon(LOCK_HELD), "complete");
    let mut restarted = f.daemon(LOCK_HELD);
    tick(&mut restarted);
    assert_eq!(
        events_of(&restarted, EventType::VerificationStarted).len(),
        1,
        "verification runs after restart"
    );
}

/// Go: `TestReleasePayloadCarriesTheReleasedLock`.
#[test]
fn release_payload_carries_the_released_lock() {
    let _serial = serial();
    let f = new_repo();
    let mut d = f.daemon(LOCK_HELD);
    f.agent_finishes(&d, "complete");
    let handoffs = events_of(&d, EventType::HandoffRequest);
    assert_eq!(handoffs.len(), 1);
    let Some(Value::Object(lock)) = handoffs[0].payload.get("released_lock") else {
        panic!("{handoffs:?}");
    };
    assert_eq!(lock.get("agent_id"), Some(&text("claude")));
    assert_eq!(handoffs[0].payload.get("task_id"), Some(&text("TASK-1")));
    assert_eq!(handoffs[0].source_agent, "claude");
    // Releasing with no lock held records null.
    release(
        &d.locks,
        &d.bus,
        "claude",
        "complete",
        "",
        false,
        Some(&mut d.git),
    )
    .unwrap();
    let last = &events_of(&d, EventType::HandoffRequest)[1];
    assert_eq!(
        last.payload.get("released_lock"),
        Some(&Value::Null),
        "released_lock should be null: {:?}",
        last.payload
    );
    assert_eq!(last.payload.get("task_id"), Some(&text("unknown")));
}

/// Go: `TestCoordinationFileReleaseIsNeverShipped`.
#[test]
fn coordination_file_release_is_never_shipped() {
    let _serial = serial();
    let f = new_repo();
    let mut d = f.daemon(LOCK_HELD);
    let coord = "coordination.md";
    d.config.coordination_file = Some(coord.to_owned());
    std::fs::write(
        f.repo.join(coord),
        "- **Active writer:** claude, auth work\r\n",
    )
    .unwrap();
    d.check_coordination_file();
    let lock = d.locks.current_lock().unwrap_or_default();
    assert_eq!(lock.get("agent_id"), Some(&text("claude")), "{lock:?}");
    assert_eq!(lock.get("scope"), Some(&text("claude, auth work")));
    assert_eq!(lock.get("task_id"), Some(&text("auto_task")));
    std::fs::write(f.repo.join(coord), "- **Active writer:** none\n").unwrap();
    d.check_coordination_file();
    tick(&mut d);
    let handoffs = events_of(&d, EventType::HandoffRequest);
    assert_eq!(handoffs.len(), 1, "{handoffs:?}");
    assert_eq!(handoffs[0].payload.get("status"), Some(&text("unknown")));
    assert!(matches!(
        handoffs[0].payload.get("released_lock"),
        Some(Value::Object(_))
    ));
    assert_eq!(
        handoffs[0].payload.get("note"),
        Some(&text("Writer released via coordination file"))
    );
    assert_eq!(handoffs[0].source_agent, "claude");
    assert!(
        events_of(&d, EventType::VerificationStarted).is_empty(),
        "a coordination-file release shipped"
    );
    let claims = events_of(&d, EventType::AgentClaim);
    assert_eq!(claims.len(), 1);
    assert_eq!(
        claims[0].payload,
        Map::from([("scope".to_owned(), text("claude, auth work"))])
    );
}

/// No Go test: `OnFilesystemChange` reports what the watcher found, relative to the
/// root, at most 5 samples, and checks the coordination file when it is among them.
#[test]
fn filesystem_change_emits_progress_and_checks_the_coordination_file() {
    let _serial = serial();
    let f = new_repo();
    let mut d = f.daemon(LOCK_HELD);
    // Windows also checks that a `\` in the setting matches; on Unix `\` is part of a
    // file name, so Go would read a file literally named `docs\coord.md` there.
    let coord_setting = if cfg!(windows) {
        "docs\\coord.md"
    } else {
        "docs/coord.md"
    };
    d.config.coordination_file = Some(coord_setting.to_owned());
    std::fs::create_dir_all(f.repo.join("docs")).unwrap();
    std::fs::write(
        f.repo.join("docs").join("coord.md"),
        "- **Active writer:** codex\n",
    )
    .unwrap();
    let root = Path::new(&d.root).to_path_buf();
    let outside = root.parent().unwrap().join("elsewhere.txt");
    let mut paths: Vec<String> = ["a", "b", "c", "d", "e", "f"]
        .iter()
        .map(|n| root.join(n).to_str().unwrap().to_owned())
        .collect();
    paths.push(outside.to_str().unwrap().to_owned());
    d.on_filesystem_change(&paths);
    let progress = events_of(&d, EventType::TaskProgress);
    assert_eq!(progress.len(), 1);
    assert_eq!(progress[0].source_agent, "untracked");
    assert_eq!(
        progress[0].payload,
        Map::from([
            ("changed_count".to_owned(), Value::Number(6.0)),
            (
                "sample_files".to_owned(),
                Value::Array(["a", "b", "c", "d", "e"].iter().map(|s| text(s)).collect())
            ),
            ("task_id".to_owned(), Value::Null),
        ])
    );
    assert!(
        !d.locks.is_locked(),
        "the coordination file was not among the changes"
    );

    let coord = root.join("docs").join("coord.md");
    d.on_filesystem_change(&[coord.to_str().unwrap().to_owned()]);
    let lock = d.locks.current_lock().unwrap_or_default();
    assert_eq!(lock.get("agent_id"), Some(&text("codex")));
    let progress = events_of(&d, EventType::TaskProgress);
    assert_eq!(progress.len(), 2);
    // The second report was emitted before the claim: no lock was held yet.
    assert_eq!(progress[1].source_agent, "untracked");

    d.on_filesystem_change(&[root.join("a").to_str().unwrap().to_owned()]);
    let progress = events_of(&d, EventType::TaskProgress);
    assert_eq!(progress[2].source_agent, "codex");
    assert_eq!(progress[2].payload.get("task_id"), Some(&text("auto_task")));
}

/// No Go test: `Start` saves the cursor, then the watcher's reports reach the bus while
/// the loop ticks, until it is stopped.
#[test]
fn start_reports_watched_changes_until_stopped() {
    let _serial = serial();
    let f = new_repo();
    let mut d = f.daemon(LOCK_HELD);
    d.config.debounce_ms = 50;
    let bus = d.bus.clone();
    let cursor = Path::new(&d.dir).join("daemon_cursor.json");
    let stop = StopSignal::new();
    let signal = stop.clone();
    let loop_thread =
        std::thread::spawn(move || d.start(&signal, Duration::from_millis(50)).map(|()| d));
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut found = None;
    while found.is_none() && Instant::now() < deadline {
        std::fs::write(f.repo.join("wip.py"), "x = 1\n").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        found = bus
            .read_events(0.0, 1000)
            .into_iter()
            .find(|e| e.event_type == EventType::TaskProgress);
    }
    stop.stop();
    let d = loop_thread.join().unwrap().unwrap();
    let found = found.expect("no TASK_PROGRESS from the watcher");
    let Some(Value::Array(sample)) = found.payload.get("sample_files") else {
        panic!("{found:?}");
    };
    assert!(sample.contains(&text("wip.py")), "{sample:?}");
    assert!(cursor.is_file(), "start did not save the cursor");
    assert_eq!(d.state, State::ReadyNeedsVerify, "the loop did not tick");
}

/// No Go test: `Start` gives the watcher the configured debounce. Changes that keep
/// coming within it are reported only once they stop.
///
/// A machine that stalls for longer than the debounce makes a pause in the changes, and
/// the watcher may then report early, as Go's does. So an early report that came a full
/// debounce after the first change is tried again; one that came sooner fails at once. A
/// wrong debounce, or one that doesn't restart, reports early every time.
#[test]
fn start_waits_for_the_configured_debounce() {
    let _serial = serial();
    let early: Vec<String> = (0..3).map_while(|_| reported_early().err()).collect();
    assert!(
        early.len() < 3,
        "reported before the debounce ended: {early:#?}"
    );
}

/// One try: an error is an early report that a stalled machine could explain.
fn reported_early() -> Result<(), String> {
    const DEBOUNCE: f64 = 1.5;
    let f = new_repo();
    let mut d = f.daemon(LOCK_HELD);
    d.config.debounce_ms = 1500;
    let bus = d.bus.clone();
    let stop = StopSignal::new();
    let signal = stop.clone();
    let loop_thread = std::thread::spawn(move || d.start(&signal, Duration::from_millis(50)));
    let now = || {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        since.unwrap().as_secs_f64()
    };
    let start = now();
    // When each report came, in seconds since the first change.
    let progress = || -> Vec<f64> {
        bus.read_events(0.0, 1000)
            .into_iter()
            .filter(|e| e.event_type == EventType::TaskProgress)
            .map(|e| e.timestamp - start)
            .collect()
    };
    // Writes every 200 ms for 4 s: each restarts the 1.5 s debounce.
    let mut writes = Vec::new();
    for i in 0..20 {
        writes.push(now() - start);
        std::fs::write(f.repo.join("wip.py"), format!("x = {i}\n")).unwrap();
        std::thread::sleep(Duration::from_millis(200));
    }
    let during = progress();
    let deadline = Instant::now() + Duration::from_secs(20);
    while progress().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    let after = progress();
    stop.stop();
    loop_thread.join().unwrap().unwrap();
    let first = *after.first().expect("never reported");
    assert!(
        first >= DEBOUNCE - 0.05,
        "reported {first:.3} s after the first change"
    );
    if during.is_empty() {
        return Ok(());
    }
    Err(format!("reports at {during:.3?}, changes at {writes:.3?}"))
}

/// No Go test (Go's comment in `Tick`): the cursor is saved before a handoff is
/// handled, so a restarted daemon never ships the same handoff again.
#[test]
fn a_handled_handoff_is_not_replayed_after_restart() {
    let _serial = serial();
    let f = new_repo();
    let mut d = f.daemon(FAILS);
    d.save_cursor().unwrap(); // what Start records before its loop
    f.agent_finishes(&d, "complete");
    tick(&mut d);
    let mut restarted = f.daemon(FAILS);
    tick(&mut restarted);
    assert_eq!(
        events_of(&restarted, EventType::VerificationStarted).len(),
        1
    );
}

#[path = "daemon_detail_tests.rs"]
mod detail_tests;

#[path = "daemon_gitsync_tests.rs"]
mod gitsync_tests;

#[path = "daemon_handoff_tests.rs"]
mod handoff_tests;

#[path = "daemon_hardening_tests.rs"]
mod hardening_tests;

#[path = "daemon_publish_tests.rs"]
mod publish_tests;

#[path = "daemon_remote_tests.rs"]
mod remote_tests;

/// Go: `TestStoppingTheDaemonStopsThePipeline`.
#[test]
fn stopping_the_daemon_stops_the_pipeline() {
    let _serial = serial();
    let f = new_repo();
    let mut d = f.daemon(HANGS);
    let marker = f.repo.with_file_name("ran");
    let hook = format!("echo ran > \"{}\"", marker.to_str().unwrap());
    d.config.pipeline.post_sync_command = Some(hook.clone());
    d.config.pipeline.on_error_command = Some(hook);
    std::fs::write(f.repo.join(".gitignore"), ".orchestra/\nverify.started\n").unwrap();
    f.agent_finishes(&d, "complete");
    f.agent_finishes(&d, "complete"); // a second handoff in the same batch
    d.cursor = 0;
    d.save_cursor().unwrap();
    let stop = StopSignal::new();
    let started = f.repo.join("verify.started");
    let mut d = std::thread::scope(|scope| {
        let running = scope.spawn(|| {
            d.start(&stop, Duration::from_millis(10)).unwrap();
            d
        });
        let limit = Instant::now() + Duration::from_secs(20);
        while !started.exists() && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(10));
        }
        stop.stop();
        let asked = Instant::now();
        let d = running.join().unwrap();
        assert!(asked.elapsed() < Duration::from_secs(30), "it went on");
        d
    });
    assert!(started.exists(), "Verify never started");
    assert_eq!(f.head(), f.base_sha, "it still committed");
    assert!(!marker.exists(), "it still ran a hook");
    assert_eq!(events_of(&d, EventType::VerificationStarted).len(), 1);
    let skipped = events_of(&d, EventType::CustomEvent);
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert_eq!(
        skipped[0].payload.get("reason"),
        Some(&text("daemon_stopped"))
    );
    // Go: `TestAStoppedDaemonCommitsNothing`: stopped after Verify passed.
    let want = d.git.snapshot().unwrap();
    assert!(!d.execute_git_sync(Some(&want)));
    assert_eq!(f.head(), f.base_sha);
    let failed = events_of(&d, EventType::GitSyncFailed);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0].payload.get("step"), Some(&text("stopped")));
    assert_eq!(
        failed[0].payload.get("error"),
        Some(&text("the daemon was stopped before the commit"))
    );
}
