//! The session manager, ported from Go's `internal/app/sessions_test.go` and
//! `fake_test.go`. Each test names the Go test it matches.

use std::sync::Condvar;
use std::time::Instant;

use super::*;
use crate::app::test_dir::TestDir;
use crate::players::{
    CleanupError, ERROR, Event, ImageSender, PERMISSION_REQUESTED, PermissionError,
    SESSION_STARTED, SendError, TEXT_DELTA, TURN_COMPLETED,
};
use crate::store::{NewSession, Record};

/// Go's `gate`: a resettable event.
#[derive(Default)]
pub(crate) struct Gate {
    set: Mutex<bool>,
    changed: Condvar,
}

impl Gate {
    pub(crate) fn set(&self) {
        *lock(&self.set) = true;
        self.changed.notify_all();
    }

    pub(crate) fn clear(&self) {
        *lock(&self.set) = false;
    }

    fn is_set(&self) -> bool {
        *lock(&self.set)
    }

    /// Waits until set or `ctx` is cancelled; true if set.
    fn wait_or(&self, ctx: &Context) -> bool {
        let mut set = lock(&self.set);
        while !*set {
            if ctx.is_cancelled() {
                return false;
            }
            set = self
                .changed
                .wait_timeout(set, Duration::from_millis(5))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }

    /// Waits up to 30 s: for a gate the test sets only after a slow step.
    pub(crate) fn wait_long(&self) {
        let until = Instant::now() + Duration::from_secs(30);
        while !self.is_set() {
            assert!(Instant::now() < until, "timed out waiting for gate");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub(crate) fn wait(&self) {
        let until = Instant::now() + Duration::from_secs(5);
        while !self.is_set() {
            assert!(Instant::now() < until, "timed out waiting for gate");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

#[path = "manager/recovery_tests.rs"]
mod recovery;

#[path = "manager/permission_tests.rs"]
mod permission;

#[path = "manager/change_tests.rs"]
mod change;

#[path = "manager/remove_tests.rs"]
mod remove;

type CustomSend =
    Box<dyn Fn(&Context, &str, players::Emit<'_>) -> Result<(), SendError> + Send + Sync>;
type OnAnswer = Arc<dyn Fn(&str) -> Result<(), PermissionError> + Send + Sync>;

/// Go's `controlledPlayer`: a real in-process producer whose lifetime is independent of
/// any subscriber.
pub(crate) struct ControlledPlayer {
    pub(crate) started: Gate,
    pub(crate) proceed: Gate,
    session_id: String,
    pub(crate) permission: Mutex<bool>,
    inner: Mutex<Inner>,
    send: Mutex<Option<CustomSend>>,
    /// Go's `onCleanup`: runs at the start of a cleanup.
    on_cleanup: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    /// Takes the answers (by request id) instead of letting the turn go on.
    on_answer: Mutex<Option<OnAnswer>>,
    /// Go's `seeingPlayer`: accepts images and records them.
    pub(crate) seeing: bool,
    pub(crate) got: Mutex<Vec<Image>>,
}

#[derive(Default)]
struct Inner {
    cancelled: bool,
    history: Vec<String>,
    cleanup_err: Option<String>,
    snapshot_calls: usize,
}

impl ControlledPlayer {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            started: Gate::default(),
            proceed: Gate::default(),
            session_id: "backend-one".to_owned(),
            permission: Mutex::new(false),
            inner: Mutex::new(Inner::default()),
            send: Mutex::new(None),
            on_cleanup: Mutex::new(None),
            on_answer: Mutex::new(None),
            seeing: false,
            got: Mutex::new(Vec::new()),
        })
    }

    pub(crate) fn seeing() -> Arc<Self> {
        let mut p = Arc::into_inner(Self::new()).unwrap();
        p.seeing = true;
        Arc::new(p)
    }

    pub(crate) fn set_send(&self, f: CustomSend) {
        *lock(&self.send) = Some(f);
    }

    /// Makes every cleanup wait for one message on the returned channel.
    pub(crate) fn hold_cleanup(&self) -> mpsc::Sender<()> {
        let (go_on, asked) = mpsc::channel();
        let asked = Mutex::new(asked);
        self.set_on_cleanup(Box::new(move || {
            let _ = lock(&asked).recv_timeout(Duration::from_secs(30));
        }));
        go_on
    }

    pub(crate) fn set_on_cleanup(&self, f: Box<dyn Fn() + Send + Sync>) {
        *lock(&self.on_cleanup) = Some(f);
    }

    pub(crate) fn set_cleanup_err(&self, err: &str) {
        lock(&self.inner).cleanup_err = Some(err.to_owned());
    }

    pub(crate) fn history(&self) -> Vec<String> {
        lock(&self.inner).history.clone()
    }

    pub(crate) fn cancelled(&self) -> bool {
        lock(&self.inner).cancelled
    }

    fn snapshot_calls(&self) -> usize {
        lock(&self.inner).snapshot_calls
    }
}

fn ev(kind: &str, pairs: Vec<(&str, Value)>) -> Event {
    Event::new(
        kind,
        pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
    )
}

fn s(text: &str) -> Value {
    Value::String(text.to_owned())
}

impl Player for ControlledPlayer {
    fn id(&self) -> &str {
        "codex"
    }

    fn session_id(&self) -> String {
        self.session_id.clone()
    }

    fn send(&self, ctx: &Context, prompt: &str, emit: players::Emit<'_>) -> Result<(), SendError> {
        lock(&self.inner).history.push(prompt.to_owned());
        if let Some(custom) = &*lock(&self.send) {
            return custom(ctx, prompt, emit);
        }
        emit(ev(
            SESSION_STARTED,
            vec![
                ("backend_session_id", s(&self.session_id)),
                ("model", Value::Null),
            ],
        ));
        self.started.set();
        emit(ev(TEXT_DELTA, vec![("text", s("first"))]));
        if *lock(&self.permission) {
            emit(ev(
                PERMISSION_REQUESTED,
                vec![
                    ("request_id", s("approval")),
                    ("tool", s("run_command")),
                    (
                        "input",
                        Value::Object(Map::from([("command".to_owned(), s("echo test"))])),
                    ),
                    ("reason", s("test")),
                ],
            ));
        }
        if !self.proceed.wait_or(ctx) {
            lock(&self.inner).cancelled = true;
            return Err(SendError::Cancelled);
        }
        emit(ev(TEXT_DELTA, vec![("text", s("last"))]));
        emit(ev(TURN_COMPLETED, vec![("stop_reason", s("end_turn"))]));
        Ok(())
    }

    fn answer_permission(&self, rid: &str, allow: bool) -> Result<(), PermissionError> {
        let word = if allow { "allowed" } else { "denied" };
        lock(&self.inner).history.push(word.to_owned());
        // Cloned: answers to several requests may run at the same time.
        let hook = lock(&self.on_answer).clone();
        if let Some(hook) = hook {
            return hook(rid);
        }
        self.proceed.set();
        Ok(())
    }

    fn cleanup(&self) -> Result<(), CleanupError> {
        if let Some(hook) = &*lock(&self.on_cleanup) {
            hook();
        }
        match &lock(&self.inner).cleanup_err {
            Some(err) => Err(CleanupError::Start(err.clone())),
            None => Ok(()),
        }
    }

    fn image_sender(&self) -> Option<&dyn ImageSender> {
        self.seeing.then_some(self as &dyn ImageSender)
    }

    fn snapshotter(&self) -> Option<&dyn players::Snapshotter> {
        Some(self)
    }
}

impl ImageSender for ControlledPlayer {
    fn accepts_images(&self) -> bool {
        true
    }

    fn send_with_images(
        &self,
        ctx: &Context,
        prompt: &str,
        images: &[Image],
        emit: players::Emit<'_>,
    ) -> Result<(), SendError> {
        lock(&self.got).extend_from_slice(images);
        self.send(ctx, prompt, emit)
    }
}

impl players::Snapshotter for ControlledPlayer {
    fn snapshot_state(&self) -> Map {
        let mut inner = lock(&self.inner);
        inner.snapshot_calls += 1;
        let history = inner.history.iter().map(|h| s(h)).collect();
        Map::from([("history".to_owned(), Value::Array(history))])
    }

    fn snapshot_revision(&self) -> i64 {
        lock(&self.inner).history.len() as i64
    }

    fn restore_state(&self, state: Map) -> Result<(), String> {
        let Some(Value::Array(raw)) = state.get("history") else {
            return Err("bad state".to_owned());
        };
        lock(&self.inner).history = raw
            .iter()
            .map(|v| match v {
                Value::String(s) => s.clone(),
                _ => String::new(),
            })
            .collect();
        Ok(())
    }
}

/// A player handed out by the fixture's factory.
pub(crate) struct Shared(pub(crate) Arc<ControlledPlayer>);

impl Player for Shared {
    fn id(&self) -> &str {
        self.0.id()
    }
    fn session_id(&self) -> String {
        self.0.session_id()
    }
    fn send(&self, ctx: &Context, prompt: &str, emit: players::Emit<'_>) -> Result<(), SendError> {
        self.0.send(ctx, prompt, emit)
    }
    fn answer_permission(&self, rid: &str, allow: bool) -> Result<(), PermissionError> {
        self.0.answer_permission(rid, allow)
    }
    fn cleanup(&self) -> Result<(), CleanupError> {
        self.0.cleanup()
    }
    fn image_sender(&self) -> Option<&dyn ImageSender> {
        self.0.image_sender()
    }
    fn snapshotter(&self) -> Option<&dyn players::Snapshotter> {
        self.0.snapshotter()
    }
}

/// A factory that hands out `player` and records each session it was asked for.
pub(crate) fn factory_of(
    player: &Arc<Mutex<Arc<ControlledPlayer>>>,
    constructed: &Arc<Mutex<Vec<Session>>>,
) -> Factory {
    let (player, constructed) = (Arc::clone(player), Arc::clone(constructed));
    Arc::new(move |session: &Session, _cwd: &str| {
        lock(&constructed).push(session.clone());
        let p: Box<dyn Player> = Box::new(Shared(Arc::clone(&lock(&player))));
        Ok(p)
    })
}

/// Go's `sessionFixture`.
struct Fixture {
    project: std::path::PathBuf,
    data: std::path::PathBuf,
    store: SharedStore,
    hub: Arc<Hub>,
    player: Arc<Mutex<Arc<ControlledPlayer>>>,
    constructed: Arc<Mutex<Vec<Session>>>,
    manager: Arc<Manager>,
    sid: String,
    _dir: TestDir,
}

impl Fixture {
    fn new(name: &str) -> Self {
        Self::with(name, |m| m)
    }

    fn with(name: &str, edit: impl FnOnce(Manager) -> Manager) -> Self {
        let dir = TestDir::new(&format!("manager-{name}"));
        let project = dir.path().join("project");
        fs::create_dir_all(&project).unwrap();
        let data = dir.path().join("data");
        let mut store = Store::open(&data).unwrap();
        let path = s(&project.to_string_lossy());
        let pid = store.add_project(&path).unwrap().id;
        let sid = new_session(&mut store, &pid, "codex");
        let store: SharedStore = Arc::new(Mutex::new(Some(store)));
        let hub = Arc::new(Hub::new());
        let player = Arc::new(Mutex::new(ControlledPlayer::new()));
        let constructed = Arc::new(Mutex::new(Vec::new()));
        let manager = Arc::new(edit(Manager::new(
            Arc::clone(&store),
            Arc::clone(&hub),
            Some(factory_of(&player, &constructed)),
            None,
        )));
        Self {
            project,
            data,
            store,
            hub,
            player,
            constructed,
            manager,
            sid,
            _dir: dir,
        }
    }

    fn player(&self) -> Arc<ControlledPlayer> {
        Arc::clone(&lock(&self.player))
    }

    fn new_manager(&mut self) {
        self.manager = Arc::new(Manager::new(
            Arc::clone(&self.store),
            Arc::clone(&self.hub),
            Some(factory_of(&self.player, &self.constructed)),
            None,
        ));
    }

    fn status(&self) -> String {
        with_store(&self.store, |st| st.session(&self.sid))
            .unwrap()
            .status
    }

    fn events(&self) -> Vec<Record> {
        with_store(&self.store, |st| st.events(&self.sid, 0, 1000)).unwrap()
    }

    fn start(&self, prompt: &str) {
        self.manager.start(&self.sid, &s(prompt), &[]).unwrap();
    }

    fn start_err(&self, sid: &str, prompt: &Value) -> ApiError {
        self.manager.start(sid, prompt, &[]).unwrap_err()
    }

    fn writer_locked(&self) -> bool {
        let dir = self.project.join(".orchestra");
        LockManager::new(&dir.to_string_lossy())
            .unwrap()
            .is_locked()
    }

    fn with_store<T>(&self, f: impl FnOnce(&mut Store) -> Result<T, StoreError>) -> T {
        with_store(&self.store, f).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.manager.close();
        if let Some(store) = lock(&self.store).take() {
            let _ = store.close();
        }
    }
}

fn new_session(store: &mut Store, pid: &str, player: &str) -> String {
    let (player, mode) = (s(player), s("edit"));
    let new = NewSession {
        player: &player,
        model: &Value::Null,
        effort: &Value::Null,
        permission: &mode,
        title: &Value::Null,
    };
    store.create_session(pid, &new, None).unwrap().id
}

fn is_conflict(err: &ApiError) -> bool {
    matches!(err, ApiError::Conflict(_))
}

fn field(rec: &Record, key: &str) -> Value {
    crate::gojson::decode(rec.payload.as_bytes())
        .unwrap()
        .into_object()
        .unwrap()
        .get(key)
        .cloned()
        .unwrap_or(Value::Null)
}

fn eventually(what: &str, cond: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !cond() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn text_delta(text: &str) -> Map {
    event(TEXT_DELTA, vec![("text", s(text))])
}

/// Go: `TestSessionDisconnectReconnectReplaysAndTurnContinues` (the subscriber part is
/// the hub's; here the turn keeps running with no subscriber and the journal holds it).
#[test]
fn session_disconnect_reconnect_replays_and_turn_continues() {
    let f = Fixture::new("reconnect");
    f.start("hello");
    let first = f.events().remove(0);
    assert_eq!(first.kind, "message.user");
    f.player().started.wait();
    assert!(!f.player().cancelled(), "the turn was cancelled");
    f.player().proceed.set();
    f.manager.wait(&f.sid);
    let texts: Vec<Value> = f
        .events()
        .iter()
        .filter(|r| r.seq > first.seq && r.kind == TEXT_DELTA)
        .map(|r| field(r, "text"))
        .collect();
    assert_eq!(texts, vec![s("first"), s("last")]);
    assert_eq!(f.events().last().unwrap().kind, TURN_COMPLETED);
    let session = f.with_store(|st| st.session(&f.sid));
    assert_eq!(session.backend_session_id.as_deref(), Some("backend-one"));
}

/// Go: `TestSessionConcurrentTurnsAndSameProjectSessionsAreBlocked`.
#[test]
fn session_concurrent_turns_and_same_project_sessions_are_blocked() {
    let f = Fixture::new("concurrent");
    f.start("first");
    assert!(is_conflict(&f.start_err(&f.sid, &s("second"))));
    let pid = f.with_store(|st| st.session(&f.sid)).project_id;
    let other = f.with_store(|st| Ok(new_session(st, &pid, "claude")));
    assert!(is_conflict(&f.start_err(&other, &s("also writes"))));
    let nested = f.project.join("sub");
    fs::create_dir_all(&nested).unwrap();
    let np = f.with_store(|st| st.add_project(&s(&nested.to_string_lossy())));
    let inner = f.with_store(|st| Ok(new_session(st, &np.id, "claude")));
    assert!(is_conflict(&f.start_err(&inner, &s("nested folder"))));
}

/// Go: `TestSessionCancelImmediatelyReleasesWriterAndCanRestart`.
#[test]
fn session_cancel_immediately_releases_writer_and_can_restart() {
    let f = Fixture::new("cancel-restart");
    f.start("cancel immediately");
    f.manager.cancel(&f.sid, false).unwrap();
    assert_eq!(f.status(), "cancelled");
    assert!(!f.writer_locked(), "writer lock still held after cancel");
    f.player().proceed.set();
    f.start("next");
    f.manager.wait(&f.sid);
    assert_eq!(f.status(), "idle");
}

/// Go: `TestSessionErrorWithoutTerminalEventMarksSessionError`.
#[test]
fn session_error_without_terminal_event_marks_session_error() {
    let f = Fixture::new("error-no-end");
    f.player().set_send(Box::new(|_, _, emit| {
        emit(ev(
            ERROR,
            vec![
                ("message", s("backend failed")),
                ("kind", s("other")),
                ("retryable", Value::Bool(false)),
            ],
        ));
        Ok(())
    }));
    f.start("fail");
    f.manager.wait(&f.sid);
    assert_eq!(f.status(), "error");
    let events = f.events();
    assert_eq!(field(events.last().unwrap(), "stop_reason"), s("error"));
}

/// Go: `TestSessionSendErrorAndPanicBecomeTurnFailures`.
#[test]
fn session_send_error_and_panic_become_turn_failures() {
    let cases: Vec<(&str, CustomSend, &str)> = vec![
        (
            "error",
            Box::new(|_, _, _| Err(SendError::Failed("boom".to_owned()))),
            "Turn failed: boom",
        ),
        (
            "panic",
            Box::new(|_, _, _| panic!("boom")),
            "Turn failed: panic: boom",
        ),
    ];
    for (name, send, message) in cases {
        let f = Fixture::new(&format!("send-{name}"));
        f.player().set_send(send);
        f.start("fail");
        f.manager.wait(&f.sid);
        assert_eq!(f.status(), "error", "{name}");
        let events = f.events();
        let n = events.len();
        assert_eq!(field(&events[n - 1], "stop_reason"), s("error"), "{name}");
        assert_eq!(field(&events[n - 2], "message"), s(message), "{name}");
    }
}

/// Go: `TestSessionCompletedPlayerIsEvictedAndReconstructedForNextTurn`.
#[test]
fn session_completed_player_is_evicted_and_reconstructed_for_next_turn() {
    let f = Fixture::new("evicted");
    f.player().proceed.set();
    f.start("first");
    f.manager.wait(&f.sid);
    assert!(
        !f.manager.has_player(&f.sid),
        "completed player still cached"
    );
    f.start("second");
    f.manager.wait(&f.sid);
    assert_eq!(lock(&f.constructed).len(), 2);
    assert_eq!(f.player().history(), vec!["first", "second"]);
}

/// Go: `TestSessionUnchangedHistoryDoesNotSnapshotEachTextDelta`.
#[test]
fn session_unchanged_history_does_not_snapshot_each_text_delta() {
    let f = Fixture::new("snapshots");
    f.start("stream");
    f.player().started.wait();
    for _ in 0..10 {
        f.manager.publish(&f.sid, &text_delta("x")).unwrap();
    }
    let calls = f.player().snapshot_calls();
    assert!(calls <= 2, "snapshot taken {calls} times");
}

/// Go: `TestSessionCleanupFailureBlocksProjectUntilExplicitConfirmation`.
#[test]
fn session_cleanup_failure_blocks_project_until_explicit_confirmation() {
    let f = Fixture::new("cleanup-failed");
    f.player().set_cleanup_err("cleanup failed");
    f.player().proceed.set();
    f.start("run");
    f.manager.wait(&f.sid);
    assert_eq!(f.status(), "cleanup_failed");
    assert_eq!(
        f.manager.cleanup_error(&f.sid).as_deref(),
        Some("cleanup failed")
    );
    assert!(f.writer_locked(), "the blocked session gave up its lease");
    assert!(is_conflict(&f.start_err(&f.sid, &s("unsafe retry"))));
    assert!(is_conflict(&f.manager.cancel(&f.sid, false).unwrap_err()));
    f.manager.cancel(&f.sid, true).unwrap();
    assert_eq!(f.status(), "cancelled");
    assert!(
        !f.writer_locked(),
        "writer lock still held after confirmation"
    );
    let last = f.events().pop().unwrap();
    assert_eq!(
        field(&last, "message"),
        s("User confirmed leftover processes are stopped.")
    );
}

/// Go: `TestSessionImmediateCancelCleanupFailureIsDurableAndBlocked`.
#[test]
fn session_immediate_cancel_cleanup_failure_is_durable_and_blocked() {
    let f = Fixture::new("cancel-cleanup");
    f.player().set_cleanup_err("cleanup failed");
    f.start("cancel before start");
    f.manager.cancel(&f.sid, false).unwrap();
    assert_eq!(f.status(), "cleanup_failed");
    assert!(f.events().iter().any(|e| e.kind == TURN_COMPLETED));
    f.manager.cancel(&f.sid, true).unwrap();
}

/// Go: `TestSessionMissingProjectIsValidationFailureBeforePlayerStarts`.
#[test]
fn session_missing_project_is_validation_failure_before_player_starts() {
    let f = Fixture::new("missing-project");
    fs::remove_dir(&f.project).unwrap();
    let err = f.start_err(&f.sid, &s("missing project"));
    assert!(matches!(err, ApiError::Request(_)), "{err:?}");
    assert!(lock(&f.constructed).is_empty());
}

/// Go: `TestSessionPromptValidation`.
#[test]
fn session_prompt_validation() {
    let f = Fixture::new("prompts");
    let long = s(&"\0".repeat(MAX_PROMPT_BYTES + 1));
    for prompt in [Value::Null, Value::Number(5.0), s(""), s("  \n"), long] {
        let err = f.start_err(&f.sid, &prompt);
        assert_eq!(
            err,
            ApiError::Request("prompt must contain 1 to 262144 UTF-8 bytes".to_owned())
        );
    }
    let at_limit = s(&"x".repeat(MAX_PROMPT_BYTES));
    f.player().proceed.set();
    f.manager.start(&f.sid, &at_limit, &[]).unwrap();
    f.manager.wait(&f.sid);
    assert!(matches!(
        f.start_err("missing", &s("hi")),
        ApiError::NotFound(_)
    ));
}

/// Rust only: a panic on the turn's coordinator thread (here from the log callback,
/// while it reports a failed cleanup) still ends the turn, so waiting for it returns
/// instead of blocking forever. Go's coordinator would crash the program.
#[test]
fn a_panicking_coordinator_still_ends_the_turn() {
    let f = Fixture::with("panicking-log", |m| Manager {
        log: Some(Arc::new(|_: &str| panic!("log refused"))),
        ..m
    });
    f.player().set_cleanup_err("still running");
    f.player().proceed.set();
    f.start("hi");
    let (manager, sid) = (Arc::clone(&f.manager), f.sid.clone());
    let waited = Context::new();
    let signal = waited.clone();
    std::thread::spawn(move || {
        manager.wait(&sid);
        signal.cancel();
    });
    assert!(
        waited.wait_timeout(Duration::from_secs(10)),
        "the turn never ended after its coordinator panicked"
    );
}

/// Go's `failedLock`.
struct FailedLock;

impl LeaseLock for FailedLock {
    fn heartbeat(&self, _: &str, _: i64) -> Result<bool, String> {
        Err("disk unavailable".to_owned())
    }
    fn release(&self, _: &str, _: bool) -> Result<bool, String> {
        Err("disk unavailable".to_owned())
    }
}

/// Go: `TestSessionHeartbeatExceptionCancelsTurnEvenIfReportingFails`.
#[test]
fn session_heartbeat_exception_cancels_turn_even_if_reporting_fails() {
    let f = Fixture::with("heartbeat-fails", |m| {
        m.with_timing(Duration::from_millis(1), players::SEND_STOP_TIMEOUT)
    });
    let stopped = Context::new();
    let ls = Lease {
        lock: Arc::new(FailedLock),
        owner: "owner".to_owned(),
    };
    let manager = Arc::clone(&f.manager);
    let signal = stopped.clone();
    // An unknown session makes the diagnostic publish fail too.
    let done = std::thread::spawn(move || {
        manager.heartbeat(&Context::new(), "no-such-session", &ls, &|| signal.cancel());
    });
    assert!(
        stopped.wait_timeout(Duration::from_secs(5)),
        "lease failure did not stop the turn"
    );
    done.join().unwrap();
}

/// Go: `TestSessionLostLeaseStopsRunningTurn`.
#[test]
fn session_lost_lease_stops_running_turn() {
    let f = Fixture::with("lost-lease", |m| {
        m.with_timing(Duration::from_millis(20), players::SEND_STOP_TIMEOUT)
    });
    f.start("long");
    f.player().started.wait();
    let dir = f.project.join(".orchestra");
    let writer = LockManager::new(&dir.to_string_lossy()).unwrap();
    // Someone force-releases the writer lock.
    writer.release("", true).unwrap();
    f.manager.wait(&f.sid);
    assert_eq!(f.status(), "cancelled");
    assert!(f.events().iter().any(|e| e.kind == ERROR
        && field(e, "message") == s("Project writer lease was lost; turn stopped.")));
}

/// Go: `TestSessionPermissionAndCancelAreSessionScoped`.
#[test]
fn session_permission_and_cancel_are_session_scoped() {
    let f = Fixture::new("permissions");
    *lock(&f.player().permission) = true;
    f.start("ask");
    eventually("pending permission", || {
        f.manager.pending(&f.sid, "approval")
    });
    assert_eq!(f.status(), "waiting_permission");
    assert!(is_conflict(
        &f.manager.answer(&f.sid, "unknown", true).unwrap_err()
    ));
    f.manager.answer(&f.sid, "approval", false).unwrap();
    assert!(is_conflict(
        &f.manager.answer(&f.sid, "approval", false).unwrap_err()
    ));
    f.manager.wait(&f.sid);
    assert_eq!(f.status(), "idle");
    assert!(f.player().history().iter().any(|h| h == "denied"));
    assert!(f.events().iter().any(|e| e.kind == "permission.answered"
        && field(e, "allow") == Value::Bool(false)
        && field(e, "request_id") == s("approval")));
    f.player().proceed.clear();
    f.start("cancel");
    f.manager.cancel(&f.sid, false).unwrap();
    assert!(f.player().cancelled(), "player not cancelled");
    assert_eq!(
        field(f.events().last().unwrap(), "stop_reason"),
        s("cancelled")
    );
    assert_eq!(f.status(), "cancelled");
}

/// Go: `TestSessionRestartRestoresPlayerStateAndBackendID`.
#[test]
fn session_restart_restores_player_state_and_backend_id() {
    let mut f = Fixture::new("restart");
    f.player().proceed.set();
    f.start("remember this");
    f.manager.wait(&f.sid);
    f.manager.close();
    *lock(&f.player) = ControlledPlayer::new();
    f.player().proceed.set();
    f.new_manager();
    f.start("follow up");
    f.manager.wait(&f.sid);
    assert_eq!(f.player().history(), vec!["remember this", "follow up"]);
    let last = lock(&f.constructed).last().cloned().unwrap();
    assert_eq!(last.backend_session_id.as_deref(), Some("backend-one"));
}

/// Go: `TestSessionInterruptedRestartRequiresStoppedProcessConfirmation`.
#[test]
fn session_interrupted_restart_requires_stopped_process_confirmation() {
    let mut f = Fixture::new("interrupted");
    f.with_store(|st| st.update_session_status(&f.sid, "running"));
    let dir = f.project.join(".orchestra");
    let old = LockManager::new(&dir.to_string_lossy()).unwrap();
    let owner = format!("session-{}-old-launch", f.sid);
    assert!(
        old.acquire(&f.sid, &owner, "local app turn", 120, false)
            .unwrap()
    );
    f.manager.close();
    let store = lock(&f.store).take().unwrap();
    store.close().unwrap();
    *lock(&f.store) = Some(crate::store::tests::open_store(&f.data));
    f.new_manager();
    assert!(is_conflict(
        &f.start_err(&f.sid, &s("resume without inspection"))
    ));
    f.manager.cancel(&f.sid, true).unwrap();
    assert!(
        !f.writer_locked(),
        "the old launch's lease was not released"
    );
    f.player().proceed.set();
    f.start("continue after inspection");
    f.manager.wait(&f.sid);
    assert_eq!(f.status(), "idle");
}

/// Go: `TestSessionCloseCancelsRunningTurnsAndRefusesNewOnes`.
#[test]
fn session_close_cancels_running_turns_and_refuses_new_ones() {
    let f = Fixture::new("close");
    f.start("long");
    f.player().started.wait();
    f.manager.close();
    assert!(
        f.player().cancelled(),
        "running turn not cancelled at shutdown"
    );
    assert_eq!(f.status(), "cancelled");
    assert!(is_conflict(&f.start_err(&f.sid, &s("after close"))));
}

/// Rust only: closing stops every agent first and then waits for all, so agents that are
/// slow to stop don't add up.
#[test]
fn closing_stops_all_agents_before_it_waits_for_one() {
    let f = Fixture::new("close-all");
    let other = f.project.with_file_name("other");
    fs::create_dir_all(&other).unwrap();
    let second = f.with_store(|st| {
        let pid = st.add_project(&s(&other.to_string_lossy()))?.id;
        Ok(new_session(st, &pid, "codex"))
    });
    // Each agent needs the other one to be told to stop before it ends itself.
    let told = [Arc::new(Gate::default()), Arc::new(Gate::default())];
    let started = [Arc::new(Gate::default()), Arc::new(Gate::default())];
    let met = Arc::new(Mutex::new(0));
    for (i, sid) in [&f.sid, &second].into_iter().enumerate() {
        let player = ControlledPlayer::new();
        let (begun, mine, theirs) = (
            Arc::clone(&started[i]),
            Arc::clone(&told[i]),
            Arc::clone(&told[1 - i]),
        );
        let met = Arc::clone(&met);
        player.set_send(Box::new(move |ctx, _, _| {
            begun.set();
            ctx.wait();
            mine.set();
            let until = Context::new();
            let limit = until.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(2));
                limit.cancel();
            });
            if theirs.wait_or(&until) {
                *lock(&met) += 1;
            }
            Err(SendError::Cancelled)
        }));
        *lock(&f.player) = player;
        f.manager.start(sid, &s("long"), &[]).unwrap();
        started[i].wait();
    }
    f.manager.close();
    assert_eq!(
        *lock(&met),
        2,
        "one agent was waited for before the other was stopped"
    );
    for sid in [&f.sid, &second] {
        assert_eq!(f.with_store(|st| st.session(sid)).status, "cancelled");
    }
}

/// Rust only: an agent is stopped at shutdown even if that can't be written down.
#[test]
fn closing_stops_an_agent_whose_status_cannot_be_saved() {
    let f = Fixture::new("close-unsaved");
    f.start("long");
    f.player().started.wait();
    drop(lock(&f.store).take());
    f.manager.close();
    assert!(f.player().cancelled(), "the agent went on");
}

/// Rust only: a closed or discarded session takes no more turns (Go's `closedStatus`
/// check in `StartWithImages`).
#[test]
fn merged_sessions_take_no_turns() {
    let f = Fixture::new("merged");
    f.with_store(|st| st.update_session_status(&f.sid, "merged"));
    assert_eq!(
        f.start_err(&f.sid, &s("more")),
        ApiError::Conflict("This session was merged; start a new session".to_owned())
    );
}

/// Go: `TestSessionCancelIsBoundedWhenTheAgentNeverReturns` (`cleanup_test.go`). A
/// cancel returns within the send-stop limit; what the stuck agent emits after its turn
/// ended is dropped, and the session refuses a new turn.
#[test]
fn session_cancel_is_bounded_when_the_agent_never_returns() {
    let f = Fixture::with("bounded", |m| {
        m.with_timing(DEFAULT_HEARTBEAT, Duration::from_millis(100))
    });
    let (started, release, returned) = (
        Arc::new(Gate::default()),
        Arc::new(Gate::default()),
        Arc::new(Gate::default()),
    );
    let (st, rel, ret) = (
        Arc::clone(&started),
        Arc::clone(&release),
        Arc::clone(&returned),
    );
    f.player().set_send(Box::new(move |_, _, emit| {
        st.set();
        rel.wait_long();
        emit(ev(TEXT_DELTA, vec![("text", s("too late"))]));
        ret.set();
        Ok(())
    }));
    f.start("ignore cancellation");
    started.wait();
    let begun = Instant::now();
    f.manager.cancel(&f.sid, false).unwrap();
    assert!(begun.elapsed() < Duration::from_secs(20), "cancel hung");
    assert_eq!(f.status(), "cleanup_failed");
    let before = f.events().len();
    release.set();
    returned.wait();
    // The turn thread may still be dropping the late event; give it a moment.
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        f.events().len(),
        before,
        "the stuck agent added events after its turn ended"
    );
    assert!(is_conflict(&f.start_err(&f.sid, &s("unsafe retry"))));
}

/// Go: `TestConfirmIsRefusedWhileAStuckAgentIsStillRunning`. A send that never returns
/// after a cancel is stuck; its cleanup isn't asked for, the session is blocked, and
/// confirming waits until it returns (Go's `ErrSendStuck` path).
#[test]
fn a_stuck_send_blocks_the_session_until_it_returns() {
    let f = Fixture::with("stuck", |m| {
        m.with_timing(DEFAULT_HEARTBEAT, Duration::from_millis(50))
    });
    let release = Arc::new(Gate::default());
    let gate = Arc::clone(&release);
    f.player().set_send(Box::new(move |_, _, _| {
        gate.wait();
        Err(SendError::Cancelled)
    }));
    f.start("hang");
    f.manager.cancel(&f.sid, false).unwrap();
    assert_eq!(f.status(), "cleanup_failed");
    let err = f.manager.cancel(&f.sid, true).unwrap_err();
    assert!(
        err.to_string().starts_with("The agent is still stopping"),
        "{err}"
    );
    assert!(is_conflict(&f.start_err(&f.sid, &s("beside the agent"))));
    release.set();
    eventually("the stuck send to return", || {
        f.manager.cancel(&f.sid, true).is_ok()
    });
    assert_eq!(f.status(), "cancelled");
}

/// Rust only: a system that can't start the turn's threads refuses the turn before
/// the message is journaled, and the writer lock is released (Go can't fail here).
#[test]
fn a_turn_whose_threads_cannot_start_is_refused_cleanly() {
    fn refuse(_: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
        Err(std::io::Error::other("no threads"))
    }
    let f = Fixture::with("no-threads", |m| m.with_spawn(refuse));
    let err = f.start_err(&f.sid, &s("hello"));
    assert_eq!(
        err,
        ApiError::Internal("could not start a turn thread: no threads".to_owned())
    );
    assert!(f.events().is_empty(), "the message was journaled");
    assert!(!f.writer_locked(), "the writer lock was kept");
    assert!(!f.manager.busy(&f.sid));
}

/// Go's `overlaps` and `within`.
#[test]
fn folders_overlap_when_one_contains_the_other() {
    let sep = std::path::MAIN_SEPARATOR;
    let a = format!("{sep}work{sep}project");
    let b = format!("{a}{sep}sub");
    let sibling = format!("{a}-other");
    assert!(overlaps(&a, &b) && overlaps(&b, &a) && overlaps(&a, &a));
    assert!(!overlaps(&a, &sibling));
    assert!(overlaps(&format!("{a}{sep}"), &a));
}
