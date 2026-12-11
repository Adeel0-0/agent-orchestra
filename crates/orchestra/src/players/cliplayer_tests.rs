//! Go: `internal/players/cliplayer_test.go` and the CLI player half of
//! `cleanup_test.go`, with `examples/players_helper.rs` as the fake agent CLI.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::super::codex::CodexMapper;
use super::super::mappers_tests::{FIXTURES, count, text_of};
use super::super::tests::TempDir;
use super::*;
use crate::players::mapper::kinds;
use crate::players::{ERROR, TURN_COMPLETED};

/// The fake CLI (Go: `os.Args[0]`, the test binary in helper mode).
pub(crate) fn helper() -> String {
    let exe = std::env::current_exe().unwrap_or_else(|err| panic!("{err}"));
    let name = format!("players_helper{}", std::env::consts::EXE_SUFFIX);
    let found = exe
        .ancestors()
        .skip(1)
        .map(|dir| dir.join("examples").join(&name))
        .find(|path| path.is_file());
    let Some(path) = found else {
        panic!("examples/{name} is missing: run `cargo test` without `--lib` so it is built");
    };
    path.to_string_lossy().into_owned()
}

/// The fake's grandchild delay (`players_helper.rs`), plus a margin.
const MARKER_DEADLINE: Duration = Duration::from_secs(12);

/// The file the fake's grandchild creates when it starts.
fn started_file(marker: &std::path::Path) -> std::path::PathBuf {
    let mut name = marker.as_os_str().to_owned();
    name.push(".started");
    name.into()
}

/// Waits for `path` to exist; when it was first seen.
fn wait_for_file(path: &std::path::Path, limit: Duration) -> Option<Instant> {
    let start = Instant::now();
    while start.elapsed() < limit {
        if path.exists() {
            return Some(Instant::now());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

/// Fails if the grandchild, started at `begun`, writes its marker before it would have
/// had to (the cancel must have ended it). No timing window: the test waits the whole
/// delay however slow the machine is.
fn assert_never_written(marker: &std::path::Path, begun: Option<Instant>) {
    let begun = begun.unwrap_or_else(Instant::now);
    std::thread::sleep(MARKER_DEADLINE.saturating_sub(begun.elapsed()));
    assert!(!marker.exists(), "grandchild survived the cancel");
}

/// One player test at a time, as Go's tests in one package run: the cancel tests'
/// limits assume a computer that isn't starting dozens of other processes.
pub(crate) fn serial() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Codex's mapper with the fake as the CLI (Go: `fakeBackend`).
struct FakeBackend {
    args: Vec<String>,
    stdin: Option<String>,
}

impl CliBackend for FakeBackend {
    fn build_command(&self, _: &str, _: &Options) -> BuiltCommand {
        let mut argv = vec![helper()];
        argv.extend(self.args.iter().cloned());
        (argv, self.stdin.clone())
    }

    fn new_mapper(&self, cwd: &str) -> Box<dyn Mapper> {
        Box::new(CodexMapper::new(cwd))
    }
}

/// Go: `missingBackend`.
struct MissingBackend;

impl CliBackend for MissingBackend {
    fn build_command(&self, _: &str, _: &Options) -> BuiltCommand {
        (vec!["definitely-not-a-real-cli-xyz".to_owned()], None)
    }

    fn new_mapper(&self, cwd: &str) -> Box<dyn Mapper> {
        Box::new(CodexMapper::new(cwd))
    }
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn fixture(name: &str) -> String {
    let path = std::path::Path::new(FIXTURES).join(name);
    crate::core::config::go_abs(&path.to_string_lossy()).unwrap_or_else(|err| panic!("{err}"))
}

fn new_fake(dir: &TempDir, list: &[&str], stdin: Option<String>) -> CliPlayer {
    let backend = FakeBackend {
        args: args(list),
        stdin,
    };
    CliPlayer::new(
        "fake",
        Box::new(backend),
        Options {
            cwd: dir.path(),
            ..Options::default()
        },
    )
    .unwrap_or_else(|err| panic!("{err}"))
}

fn send(p: &CliPlayer, ctx: &Context) -> (Result<(), SendError>, Vec<Event>) {
    let mut events = Vec::new();
    let result = p.send(ctx, "hi", &mut |e| events.push(e));
    (result, events)
}

fn run_fake(list: &[&str], stdin: Option<String>) -> (CliPlayer, Vec<Event>) {
    let dir = TempDir::new("cli");
    let p = new_fake(&dir, list, stdin);
    let (result, events) = send(&p, &Context::new());
    assert_eq!(result, Ok(()));
    (p, events)
}

#[test]
fn full_turn_and_session_id() {
    let _serial = serial();
    let (p, ev) = run_fake(&["replay", &fixture("codex_edit.jsonl")], None);
    assert_eq!(p.session_id(), "01a1d9a8-e58b-7e22-8a89-cbe634014e35");
    assert_eq!(count(&ev, TURN_COMPLETED), 1, "{:?}", kinds(&ev));
    assert_eq!(ev[ev.len() - 1].str("stop_reason"), "end_turn");
}

#[test]
fn crash_without_turn_end_still_completes() {
    let _serial = serial();
    let dir = TempDir::new("partial");
    let partial = dir.0.join("partial.jsonl");
    std::fs::write(
        &partial,
        "{\"type\":\"thread.started\",\"thread_id\":\"t\"}\n",
    )
    .unwrap_or_else(|err| panic!("{err}"));
    let (_, ev) = run_fake(&["replay", &partial.to_string_lossy(), "3"], None);
    let got = kinds(&ev);
    assert!(
        got.len() >= 2 && got[got.len() - 2..] == [ERROR, TURN_COMPLETED],
        "{got:?}"
    );
    assert!(
        ev[ev.len() - 2].str("message").contains("fake stderr line"),
        "{:?}",
        ev[ev.len() - 2]
    );
    assert_eq!(ev[ev.len() - 1].str("stop_reason"), "error");
}

#[test]
fn stdin_round_trip_with_shell_characters() {
    let _serial = serial();
    let text = r#"a & b | c %PATH% "q""#;
    let (_, ev) = run_fake(&["echo"], Some(text.to_owned()));
    assert_eq!(text_of(&ev), text);
}

#[test]
fn missing_command_completes_with_error() {
    let dir = TempDir::new("missing");
    let p = CliPlayer::new(
        "missing",
        Box::new(MissingBackend),
        Options {
            cwd: dir.path(),
            ..Options::default()
        },
    )
    .unwrap_or_else(|err| panic!("{err}"));
    let (result, ev) = send(&p, &Context::new());
    assert_eq!(result, Ok(()));
    assert_eq!(kinds(&ev), [ERROR, TURN_COMPLETED]);
    assert_eq!(ev[1].str("stop_reason"), "error");
    assert_eq!(
        p.cleanup(),
        Ok(()),
        "a CLI that never started needs no cleanup"
    );
}

/// Starts a send on another thread; the returned pair is set once a session started.
type Started = Arc<(Mutex<bool>, Condvar)>;

fn send_in_background(
    p: Arc<CliPlayer>,
    ctx: Context,
) -> (Started, std::sync::mpsc::Receiver<Result<(), SendError>>) {
    let started = Arc::new((Mutex::new(false), Condvar::new()));
    let (tx, rx) = std::sync::mpsc::channel();
    let flag = Arc::clone(&started);
    std::thread::spawn(move || {
        let result = p.send(&ctx, "hi", &mut |e| {
            if e.kind == SESSION_STARTED {
                *flag
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
                flag.1.notify_all();
            }
        });
        let _ = tx.send(result);
    });
    (started, rx)
}

fn wait_started(started: &(Mutex<bool>, Condvar), limit: Duration) -> bool {
    let guard = started
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (guard, _) = started
        .1
        .wait_timeout_while(guard, limit, |s| !*s)
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard
}

#[test]
fn cancel_kills_the_whole_tree() {
    let _serial = serial();
    let (dir, cwd) = (TempDir::new("marker"), TempDir::new("cwd"));
    let marker = dir.0.join("grandchild_survived");
    let p = Arc::new(new_fake(&cwd, &["hang", &marker.to_string_lossy()], None));
    let ctx = Context::new();
    let (started, done) = send_in_background(p, ctx.clone());
    assert!(
        wait_started(&started, Duration::from_secs(30)),
        "fake CLI never started"
    );
    let begun = wait_for_file(&started_file(&marker), Duration::from_secs(30));
    assert!(begun.is_some(), "the grandchild never started");
    let t0 = Instant::now();
    ctx.cancel(); // what Ctrl+C does
    let result = done
        .recv_timeout(Duration::from_secs(20))
        .unwrap_or_else(|_| panic!("Send did not return after cancel"));
    assert_eq!(result, Err(SendError::Cancelled));
    assert!(
        t0.elapsed() <= Duration::from_secs(10),
        "cancel took {:?}",
        t0.elapsed()
    );
    assert_never_written(&marker, begun);
}

/// A real process that really stops, but whose kill reports that it could not confirm
/// it (Go: `unconfirmedProcess`).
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

fn start_unconfirmed() -> StartFn {
    Arc::new(|argv, opts| {
        let proc = start_stream(argv, opts)?;
        Ok(Arc::new(UnconfirmedProcess(proc)) as Arc<dyn CliProcess>)
    })
}

#[test]
fn reports_failed_cleanup_however_the_turn_ends() {
    let _serial = serial();
    let cwd = TempDir::new("ends");
    let unused = cwd.0.join("unused").to_string_lossy().into_owned();
    // normal
    let mut p = new_fake(&cwd, &["replay", &fixture("codex_edit.jsonl")], None);
    p.set_start(start_unconfirmed());
    assert_eq!(send(&p, &Context::new()).0, Ok(()));
    assert!(
        matches!(p.cleanup(), Err(CleanupError::Unconfirmed(_))),
        "normal"
    );
    // cancelled
    let mut p = new_fake(&cwd, &["hang", &unused], None);
    p.set_start(start_unconfirmed());
    let ctx = Context::new();
    let result = p.send(&ctx, "hi", &mut |e| {
        if e.kind == SESSION_STARTED {
            ctx.cancel();
        }
    });
    assert_eq!(result, Err(SendError::Cancelled));
    assert!(
        matches!(p.cleanup(), Err(CleanupError::Unconfirmed(_))),
        "cancelled"
    );
    // panic in emit
    let mut p = new_fake(&cwd, &["hang", &unused], None);
    p.set_start(start_unconfirmed());
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = p.send(&Context::new(), "hi", &mut |_| panic!("emit failed"));
    }));
    assert!(caught.is_err());
    assert!(
        matches!(p.cleanup(), Err(CleanupError::Unconfirmed(_))),
        "panic"
    );
    // failed start
    let mut p = new_fake(&cwd, &[], None);
    p.set_start(Arc::new(|_, _| {
        Err(StartFailure {
            message: crate::runner::UNCONFIRMED.to_owned(),
            unconfirmed: true,
        })
    }));
    assert_eq!(send(&p, &Context::new()).0, Ok(()));
    assert!(p.cleanup().is_err(), "failed start");
}

#[test]
fn cleanup_succeeds_for_real_processes() {
    let _serial = serial();
    let (p, _) = run_fake(&["replay", &fixture("codex_edit.jsonl")], None);
    assert_eq!(p.cleanup(), Ok(()), "after a normal turn");
}

/// Never exits until killed (Go: `scriptedProcess`).
struct ScriptedProcess {
    killed: Context,
}

impl CliProcess for ScriptedProcess {
    fn lines(&self, _: &mut dyn FnMut(&str) -> bool) -> Result<(), StreamError> {
        Err(StreamError::TooLong)
    }
    fn wait(&self) -> i64 {
        self.killed.wait();
        0
    }
    fn kill(&self) -> Result<(), Unconfirmed> {
        self.killed.cancel();
        Err(Unconfirmed::new(vec!["unexpected".to_owned()]))
    }
    fn stderr(&self) -> String {
        String::new()
    }
}

#[test]
fn cli_is_stopped_when_its_output_cannot_be_read() {
    // Exit code 0: the CLI may have ended well, but some of its output is lost.
    let cwd = TempDir::new("scripted");
    let killed = Context::new();
    let proc: Arc<dyn CliProcess> = Arc::new(ScriptedProcess {
        killed: killed.clone(),
    });
    let mut p = new_fake(&cwd, &[], None);
    p.set_start(Arc::new(move |_, _| Ok(Arc::clone(&proc))));
    let p = Arc::new(p);
    let (tx, rx) = std::sync::mpsc::channel();
    let sender = Arc::clone(&p);
    std::thread::spawn(move || {
        let mut events = Vec::new();
        let result = sender.send(&Context::new(), "hi", &mut |e| events.push(e));
        let _ = tx.send((result, events));
    });
    let Ok((result, events)) = rx.recv_timeout(Duration::from_secs(10)) else {
        killed.cancel();
        panic!("Send waited for a CLI whose output nobody reads");
    };
    assert_eq!(result, Ok(()));
    let last = &events[events.len() - 1];
    assert!(
        last.kind == TURN_COMPLETED && last.str("stop_reason") == "error",
        "{last:?}"
    );
    assert_eq!(
        (count(&events, TURN_COMPLETED), count(&events, ERROR)),
        (1, 1),
        "{events:?}"
    );
    assert!(events[0].str("message").contains("output"), "{events:?}");
    assert!(p.cleanup().is_err(), "a failed stop was ignored");
}

/// An agent that Windows refused to put in a Job Object never ran, so the turn shows
/// why, and cleanup is not reported as failed (the project is not blocked).
#[test]
fn shows_a_job_object_refusal_without_failing_cleanup() {
    let cwd = TempDir::new("job");
    let mut p = new_fake(&cwd, &[], None);
    p.set_start(Arc::new(|_, _| {
        Err(StartFailure {
            message: "Windows did not let Orchestra put the agent in a Job Object".to_owned(),
            unconfirmed: false,
        })
    }));
    let (result, events) = send(&p, &Context::new());
    assert_eq!(result, Ok(()));
    let shown = format!("{events:?}");
    assert!(
        shown.contains("Job Object"),
        "the turn did not say why: {shown}"
    );
    assert_eq!(p.cleanup(), Ok(()));
}

fn no_threads() -> crate::players::cleanup::SpawnFn {
    |_| Err(std::io::Error::other("no threads left"))
}

/// A turn whose cancel watcher can't start is stopped at once and fails, instead of
/// running with a cancel that only acts at the next output line.
#[test]
fn a_cancel_watcher_that_cannot_start_stops_the_turn() {
    let _serial = serial();
    let (dir, cwd) = (TempDir::new("marker"), TempDir::new("cwd"));
    let marker = dir.0.join("grandchild_survived");
    let mut p = new_fake(&cwd, &["hang", &marker.to_string_lossy()], None);
    p.set_spawn(no_threads());
    let t0 = Instant::now();
    let (result, events) = send(&p, &Context::new());
    assert_eq!(result, Ok(()));
    assert!(
        t0.elapsed() < Duration::from_secs(20),
        "the agent ran on: {:?}",
        t0.elapsed()
    );
    let got = kinds(&events);
    assert!(
        got.len() >= 2 && got[got.len() - 2..] == [ERROR, TURN_COMPLETED],
        "{got:?}"
    );
    let message = events[events.len() - 2].str("message").to_owned();
    assert!(message.contains("no threads left"), "{message}");
    assert_eq!(p.cleanup(), Ok(()));
    // Killed at once, the CLI may not have started its grandchild at all.
    if started_file(&marker).exists() {
        assert_never_written(&marker, Some(t0));
    }
}
