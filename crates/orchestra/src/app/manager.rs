//! The session manager: one agent turn per session, run independently of HTTP requests
//! and WebSocket subscribers (Go: `Manager` in `internal/app/sessions.go`, the turn,
//! cancel, confirmation and permission parts). Publishing and subscribing live in
//! [`Hub`]; the manager adds player snapshots to what it publishes.
//!
//! Rules, as in Go: one turn per session; no two turns in overlapping folders; a
//! project with an interrupted turn or a failed cleanup stays blocked until the user
//! confirms its leftover processes are stopped; the engine's writer lock is claimed,
//! renewed every 30 s and released around every turn (kept and extended when cleanup
//! failed). Isolated sessions and their diff are in `manager/isolated.rs`, the folder
//! holds of review actions in `manager/hold.rs`, the actions in `manager/review.rs` and
//! Verify in `manager/verify.rs`, and races and relays in `manager/runs.rs`.
//!
//! Everything here blocks: the app calls it through `spawn_blocking`. Each turn runs on
//! its own threads: a coordinator, the player's send and a heartbeat. They are all
//! started before the user's message is journaled, so a system that can't start a
//! thread refuses the turn instead of leaving it half started (Go's goroutines can't
//! fail to start; see `docs/rust/PORTING.md`). No lock is held while calling a player,
//! except the turn's own outcome lock around journaling its events, as in Go.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use orchestra_platform::gopath::{self, Style};

use super::errors::ApiError;
use super::gh::run_gh;
use super::hub::{Hub, SharedStore, Snapshots};
use super::{CallbackError, Log};
use crate::core::bus::{LockManager, StopSignal};
use crate::gojson::Value;
use crate::players::{self, Context, Image, Map, NOTICE, Player};
use crate::store::{Attachment, Session, Store, StoreError, resolve_strict};

/// Go's `maxPromptBytes`.
pub(crate) const MAX_PROMPT_BYTES: usize = 256 * 1024;
/// Go's `writerLeaseSeconds`.
const WRITER_LEASE_SECONDS: i64 = 120;
/// Go's `blockedLeaseSecond`: how long a blocked session keeps the writer lock.
const BLOCKED_LEASE_SECONDS: i64 = 86400;
/// Go's `defaultHeartbeat`.
const DEFAULT_HEARTBEAT: Duration = Duration::from_secs(30);
/// Go's `defaultRunIdle`: a run's turn with no events this long is stopped.
const DEFAULT_RUN_IDLE: Duration = Duration::from_secs(30 * 60);
/// How long a request waits for a turn whose end was announced to be really over.
const SETTLE_LIMIT: Duration = Duration::from_secs(5);
/// Go's `runtimeIgnore`, written to a new `.orchestra/.gitignore`.
const RUNTIME_IGNORE: &str = "# Agent Orchestra runtime files (writer lock, events)\n*\n";

/// Builds the player for a session's next turn in a folder (Go: `Factory`). The
/// server never imports the player registry; the caller supplies this. An error is
/// an internal error (a 500, logged).
pub type Factory =
    Arc<dyn Fn(&Session, &str) -> Result<Box<dyn Player>, CallbackError> + Send + Sync>;

/// The part of the writer lock a turn renews and releases (Go: `leaseLock`).
pub(crate) trait LeaseLock: Send + Sync {
    /// Go's `Heartbeat`.
    fn heartbeat(&self, owner: &str, seconds: i64) -> Result<bool, String>;
    /// Go's `Release`.
    fn release(&self, owner: &str, force: bool) -> Result<bool, String>;
}

impl LeaseLock for LockManager {
    fn heartbeat(&self, owner: &str, seconds: i64) -> Result<bool, String> {
        LockManager::heartbeat(self, owner, seconds).map_err(|err| err.to_string())
    }

    fn release(&self, owner: &str, force: bool) -> Result<bool, String> {
        LockManager::release(self, owner, force).map_err(|err| err.to_string())
    }
}

/// A claimed writer lease (Go: `lease`).
#[derive(Clone)]
pub(crate) struct Lease {
    pub(crate) lock: Arc<dyn LeaseLock>,
    pub(crate) owner: String,
}

/// A one-way signal: set once, waited on by threads. A [`Context`] that is only ever
/// cancelled (Go: a closed channel).
type Latch = Context;

/// One turn (Go: `turn`).
struct Turn {
    /// Cancels the turn (Go: `cancel`).
    ctx: Context,
    /// Set when the turn has fully ended (Go: `done`).
    done: Latch,
    /// Set when the player's send returned, which a stuck one does after `done`.
    returned: Latch,
    /// Why cleanup was not confirmed and saved; read only after `done`.
    cleanup_err: Mutex<Option<String>>,
    /// Go's `ended` under `t.mu`: orders the status writes of cancel and answer before
    /// the turn's final status. Unlike in Go, also those of a new permission request, so
    /// that an answer can't save `running` over it.
    ended: Mutex<bool>,
    /// Set just before the turn's end is published, so whoever sees that event finds it set.
    announced: Latch,
}

impl Turn {
    fn running(&self) -> bool {
        !self.done.is_cancelled()
    }
}

/// A permission request that the running turn still needs an answer to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Request {
    /// It can be answered.
    Pending,
    /// The player is being given an answer. The request is open until that worked.
    Answering,
}

/// What the manager keeps (Go: the maps under `Manager.mu`).
#[derive(Default)]
struct State {
    closed: bool,
    players: HashMap<String, Arc<dyn Player>>,
    turns: HashMap<String, Arc<Turn>>,
    paths: HashMap<String, String>,
    /// The open permission requests by id, by session.
    permissions: HashMap<String, HashMap<String, Request>>,
    leases: HashMap<String, Lease>,
    snap_rev: HashMap<String, i64>,
    /// Folders held by a running review action, by session.
    holds: HashMap<String, Vec<String>>,
    /// Cancels each run's coordinator, by run.
    runs: HashMap<String, Context>,
    /// Projects whose next run is being made: its sessions are there, but it isn't saved yet.
    making: HashSet<String>,
}

/// The session manager (Go: `Manager`).
pub(crate) struct Manager {
    store: SharedStore,
    hub: Arc<Hub>,
    factory: Option<Factory>,
    /// Go's `launch`: part of every lease owner, so leases of an earlier run are
    /// told apart.
    launch: String,
    heartbeat_every: Duration,
    /// How long a cancelled send may take to return (Go: `sendStopLimit`).
    send_stop_limit: Duration,
    /// How long a request waits for a turn whose end was announced (see
    /// [`Manager::settle`]).
    settle_limit: Duration,
    log: Option<Log>,
    /// Go's `startMu`: serializes starts and confirmations so the overlap check is
    /// atomic.
    start_mu: Mutex<()>,
    /// Go's `runStartMu`: one run starts at a time.
    run_start_mu: Mutex<()>,
    /// Guards the record of push addresses (Go: `routesMu`).
    routes_mu: Mutex<()>,
    /// How long a run's turn may go without an event (Go: `runIdle`).
    run_idle: Duration,
    /// Go's `mu`: never held while calling out.
    state: Mutex<State>,
    /// Starts threads (tests replace it).
    spawn: SpawnFn,
    /// Background jobs (Verify and run coordinators).
    jobs: Arc<Jobs>,
    /// How long Verify's command may run (Go: `verifyTimeout`).
    verify_timeout: Duration,
    /// Runs Verify's command (tests replace it).
    run_verify: VerifyRunner,
    /// Given by [`Manager::close`]: stops running verifications.
    closing: StopSignal,
    /// Runs the GitHub CLI (tests replace it).
    pr_command: PrCommand,
}

/// Starts a thread.
pub(crate) type SpawnFn = fn(Box<dyn FnOnce() + Send>) -> std::io::Result<()>;

fn spawn_thread(f: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    std::thread::Builder::new().spawn(f).map(drop)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `f` with the open store, or fails with Go's "store is closed".
fn with_store<T>(
    store: &SharedStore,
    f: impl FnOnce(&mut Store) -> Result<T, StoreError>,
) -> Result<T, ApiError> {
    match lock(store).as_mut() {
        Some(store) => f(store).map_err(ApiError::from),
        None => Err(ApiError::Internal("store is closed".to_owned())),
    }
}

fn conflict(msg: &str) -> ApiError {
    ApiError::Conflict(msg.to_owned())
}

/// Go's `closedStatus`: a session whose review merged or discarded its work.
pub(crate) fn closed_status(status: &str) -> bool {
    status == "merged" || status == "discarded"
}

/// An event with `type` set.
fn event(kind: &str, pairs: Vec<(&str, Value)>) -> Map {
    let mut m: Map = pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    m.insert("type".to_owned(), Value::String(kind.to_owned()));
    m
}

fn error_map(message: &str) -> Map {
    players::error_event(message).to_map()
}

/// The text of a panic, as Go's `fmt.Errorf("panic: %v", r)`.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    let value = payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a non-text panic".to_owned());
    format!("panic: {value}")
}

/// What one turn's player emitted (Go: `turnOutcome`).
#[derive(Default)]
struct Outcome {
    finished: bool,
    completed: bool,
    errored: bool,
    status: String,
    failure: Option<ApiError>,
}

/// A thread waiting for its job; dropping the sender without a job ends it.
type Parked = mpsc::Sender<Box<dyn FnOnce() + Send>>;

impl Manager {
    /// Go's `NewManager`.
    pub(crate) fn new(
        store: SharedStore,
        hub: Arc<Hub>,
        factory: Option<Factory>,
        log: Option<Log>,
    ) -> Self {
        Self {
            store,
            hub,
            factory,
            launch: crate::core::model::random_hex(16),
            heartbeat_every: DEFAULT_HEARTBEAT,
            send_stop_limit: players::SEND_STOP_TIMEOUT,
            settle_limit: SETTLE_LIMIT,
            log,
            start_mu: Mutex::new(()),
            run_start_mu: Mutex::new(()),
            routes_mu: Mutex::new(()),
            run_idle: DEFAULT_RUN_IDLE,
            state: Mutex::new(State::default()),
            spawn: spawn_thread,
            jobs: Arc::default(),
            verify_timeout: DEFAULT_VERIFY_TIME,
            run_verify: verify::default_runner(),
            closing: StopSignal::new(),
            pr_command: Arc::new(run_gh),
        }
    }

    /// Changes the heartbeat and send-stop timing (tests).
    #[cfg(test)]
    pub(crate) fn with_timing(mut self, heartbeat: Duration, send_stop: Duration) -> Self {
        self.heartbeat_every = heartbeat;
        self.send_stop_limit = send_stop;
        self
    }

    /// Replaces how threads start (tests).
    #[cfg(test)]
    pub(crate) fn with_spawn(mut self, spawn: SpawnFn) -> Self {
        self.spawn = spawn;
        self
    }

    fn log(&self, line: &str) {
        if let Some(log) = &self.log {
            log(line);
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Go's `snapshot`: the player's state when its revision changed.
    fn snapshot(&self, sid: &str) -> Option<(Map, i64)> {
        let (player, last) = {
            let state = self.state();
            (
                state.players.get(sid).cloned(),
                state.snap_rev.get(sid).copied(),
            )
        };
        let sp = player.as_deref()?.snapshotter()?;
        let rev = sp.snapshot_revision();
        if last == Some(rev) {
            return None;
        }
        Some((sp.snapshot_state(), rev))
    }

    /// Go's `Publish`: journals `event` (with a player snapshot when its revision
    /// changed) and delivers the record to subscribers. It blocks.
    pub(crate) fn publish(&self, sid: &str, event: &Map) -> Result<crate::store::Record, ApiError> {
        let published = self.hub.publish_with(&self.store, sid, event, self);
        // Go's store logs a transcript mirror that can't be written; this one keeps the
        // message for its owner.
        if self.log.is_some()
            && let Ok(warnings) = with_store(&self.store, |store| Ok(store.take_warnings()))
        {
            for warning in warnings {
                self.log(&warning);
            }
        }
        published
    }

    /// Go's `publishQuiet`.
    fn publish_quiet(&self, sid: &str, event: &Map) {
        if let Err(err) = self.publish(sid, event) {
            self.log(&format!(
                "orchestra app: journal write failed for session {sid}: {err}"
            ));
        }
    }

    /// Go's `folderOf`.
    fn folder_of(&self, session: &Session) -> Result<String, ApiError> {
        if let Some(worktree) = session.worktree.as_deref().filter(|w| !w.is_empty()) {
            return Ok(worktree.to_owned());
        }
        let pid = session.project_id.clone();
        with_store(&self.store, |store| store.project(&pid)).map(|p| p.path)
    }

    /// Go's `Busy`: whether a turn is running in the session.
    pub(crate) fn busy(&self, sid: &str) -> bool {
        self.state().turns.get(sid).is_some_and(|t| t.running())
    }

    /// Waits for the session's turn if its end was already announced. The page lets the user
    /// go on as soon as it sees that event, but the agent's cleanup comes after it. Without
    /// this, a quick click was refused because "a turn is running" (Go: `settle`).
    /// After [`Manager::settle_limit`] the caller refuses as before.
    ///
    /// Hold no lock here: the end of a turn needs them.
    pub(crate) fn settle(&self, sid: &str) {
        let turn = self.state().turns.get(sid).cloned();
        if let Some(turn) = turn
            && turn.announced.is_cancelled()
        {
            let _ = turn.done.wait_timeout(self.settle_limit); // the caller looks again
        }
    }

    /// Go's `StartWithImages`: validates and begins one turn, returning once it runs.
    /// `prompt` is the JSON value sent, checked here with Go's message. `images` are
    /// already stored ([`Store::save_attachments`]).
    pub(crate) fn start(
        self: &Arc<Self>,
        sid: &str,
        prompt: &Value,
        images: &[Attachment],
    ) -> Result<(), ApiError> {
        self.settle(sid);
        self.start_turn(sid, prompt, images).map(|_| ())
    }

    /// Begins the turn without waiting for one that is ending. The result is the number of the
    /// journaled message: this turn's events come after it.
    fn start_turn(
        self: &Arc<Self>,
        sid: &str,
        prompt: &Value,
        images: &[Attachment],
    ) -> Result<i64, ApiError> {
        let _start = lock(&self.start_mu);
        if self.state().closed {
            return Err(conflict("Session manager is shutting down"));
        }
        let text = match prompt {
            Value::String(text)
                if !crate::store::py_strip(text).is_empty() && text.len() <= MAX_PROMPT_BYTES =>
            {
                text.clone()
            }
            _ => {
                return Err(ApiError::Request(
                    "prompt must contain 1 to 262144 UTF-8 bytes".to_owned(),
                ));
            }
        };
        let session = with_store(&self.store, |store| store.session(sid))?;
        if closed_status(&session.status) {
            return Err(ApiError::Conflict(format!(
                "This session was {}; start a new session",
                session.status
            )));
        }
        if self.busy(sid) {
            return Err(conflict("A turn is already running in this session"));
        }
        let folder = self.folder_of(&session)?;
        let Ok(cwd) = resolve_strict(&folder) else {
            return Err(ApiError::Request(
                "Project folder is missing or inaccessible".to_owned(),
            ));
        };
        if !fs::metadata(&cwd).is_ok_and(|m| m.is_dir()) {
            return Err(ApiError::Request(
                "Project path is no longer a folder".to_owned(),
            ));
        }
        self.check_overlap(&cwd)?;
        let writer = open_runtime_lock(&cwd, |line| self.log(line))?;
        let owner = format!("session-{sid}-{}", self.launch);
        let acquired = writer
            .acquire(sid, &owner, "local app turn", WRITER_LEASE_SECONDS, false)
            .map_err(|err| ApiError::Internal(err.to_string()))?;
        if !acquired {
            return Err(conflict("The project writer lock is held by another agent"));
        }
        let ls = Lease {
            lock: Arc::new(writer),
            owner,
        };
        // Go's deferred release when the turn did not start.
        let result = self.start_locked(sid, &session, &cwd, &text, images, &ls);
        if result.is_err() {
            // It may have been made already, from a session that can change before its next turn.
            self.forget_player(sid);
            let _ = ls.lock.release(&ls.owner, false);
        }
        result
    }

    /// The rest of [`Manager::start`], once the writer lock is held.
    fn start_locked(
        self: &Arc<Self>,
        sid: &str,
        session: &Session,
        cwd: &str,
        text: &str,
        images: &[Attachment],
        ls: &Lease,
    ) -> Result<i64, ApiError> {
        let player = self.player_for(sid, session, cwd)?;
        let mut pics = Vec::new();
        let mut user = event(
            "message.user",
            vec![("text", Value::String(text.to_owned()))],
        );
        if !images.is_empty() {
            if !player.image_sender().is_some_and(|s| s.accepts_images()) {
                return Err(ApiError::Request("This agent cannot look at images. Use Codex, Claude Code or an OpenRouter model with vision.".to_owned()));
            }
            let mut meta = Vec::new();
            for a in images {
                pics.push(Image {
                    path: a.path.to_string_lossy().into_owned(),
                    media_type: a.media_type.to_owned(),
                });
                meta.push(Value::Object(Map::from([
                    ("name".to_owned(), Value::String(a.name.clone())),
                    (
                        "media_type".to_owned(),
                        Value::String(a.media_type.to_owned()),
                    ),
                ])));
            }
            // Names only; the pictures stay in the data folder.
            user.insert("images".to_owned(), Value::Array(meta));
        }
        // Every thread of the turn starts before the message is journaled.
        let coordinator = self.park()?;
        let sender = self.park()?;
        let heartbeat = self.park()?;
        self.remember_route(&session.project_id); // before this turn can change it
        let sent = self.publish(sid, &user)?.seq;
        let turn = Arc::new(Turn {
            ctx: Context::new(),
            done: Latch::new(),
            returned: Latch::new(),
            cleanup_err: Mutex::new(None),
            ended: Mutex::new(false),
            announced: Latch::new(),
        });
        {
            let mut state = self.state();
            state.paths.insert(sid.to_owned(), cwd.to_owned());
            state.leases.insert(sid.to_owned(), ls.clone());
            state.turns.insert(sid.to_owned(), Arc::clone(&turn));
        }
        let job = TurnJob {
            manager: Arc::clone(self),
            sid: sid.to_owned(),
            prompt: text.to_owned(),
            images: pics,
            player,
            lease: ls.clone(),
            turn,
            sender,
            heartbeat,
        };
        // The parked thread is waiting, so sending cannot fail.
        let _ = coordinator.send(Box::new(move || job.run()));
        Ok(sent)
    }

    /// Starts a thread that waits for its job.
    fn park(&self) -> Result<Parked, ApiError> {
        let (tx, rx) = mpsc::channel::<Box<dyn FnOnce() + Send>>();
        (self.spawn)(Box::new(move || {
            if let Ok(job) = rx.recv() {
                job();
            }
        }))
        .map_err(|err| ApiError::Internal(format!("could not start a turn thread: {err}")))?;
        Ok(tx)
    }

    /// Go's `checkOverlap`.
    fn check_overlap(&self, cwd: &str) -> Result<(), ApiError> {
        let blocked = with_store(&self.store, |store| store.blocked_sessions())?;
        for b in blocked {
            if self.busy(&b.session.id) {
                continue; // a running turn, whose folder is in `paths` below
            }
            let folder = b
                .session
                .worktree
                .filter(|w| !w.is_empty())
                .unwrap_or(b.path);
            if overlaps(cwd, &resolve_loose(&folder)) {
                return Err(conflict(
                    "Project has an interrupted turn or failed cleanup. Stop leftover processes, then confirm_stopped through the cancel endpoint.",
                ));
            }
        }
        let state = self.state();
        if state.paths.values().any(|path| overlaps(cwd, path)) {
            return Err(conflict(
                "Another session is running in this project or an overlapping folder",
            ));
        }
        let mut held = state.holds.values().flatten();
        if held.any(|path| overlaps(cwd, path)) {
            return Err(conflict(
                "A review action (commit, merge, verify...) is running in this folder",
            ));
        }
        Ok(())
    }

    /// Go's `playerFor`: the cached player, or a new one with its saved state.
    fn player_for(
        &self,
        sid: &str,
        session: &Session,
        cwd: &str,
    ) -> Result<Arc<dyn Player>, ApiError> {
        if let Some(player) = self.state().players.get(sid) {
            return Ok(Arc::clone(player));
        }
        let Some(factory) = &self.factory else {
            return Err(ApiError::Internal(
                "no player factory configured".to_owned(),
            ));
        };
        let player: Arc<dyn Player> =
            Arc::from(factory(session, cwd).map_err(|err| ApiError::Internal(err.to_string()))?);
        if let Some(sp) = player.snapshotter() {
            let owned = sid.to_owned();
            let saved = with_store(&self.store, move |store| store.player_state(&owned))?;
            if let Some(state) = saved.and_then(Value::into_object) {
                sp.restore_state(state).map_err(ApiError::Internal)?;
            }
        }
        self.state()
            .players
            .insert(sid.to_owned(), Arc::clone(&player));
        Ok(player)
    }

    /// The next turn makes a new player, from the session as it is then. Only while no turn of
    /// the session runs.
    fn forget_player(&self, sid: &str) {
        let mut state = self.state();
        state.players.remove(sid);
        state.snap_rev.remove(sid);
    }

    /// Go's `release`: forgets the turn's player and releases its writer lease.
    fn release(&self, sid: &str) {
        let ls = {
            let mut state = self.state();
            state.players.remove(sid);
            state.snap_rev.remove(sid);
            state.permissions.remove(sid);
            state.paths.remove(sid);
            state.leases.remove(sid)
        };
        if let Some(ls) = ls
            && let Err(err) = ls.lock.release(&ls.owner, false)
        {
            self.log(&format!(
                "orchestra app: writer lock release failed for session {sid}: {err}"
            ));
        }
    }

    /// Go's `Wait`: blocks until the session's current turn, if any, has fully ended.
    pub(crate) fn wait(&self, sid: &str) {
        let turn = self.state().turns.get(sid).cloned();
        if let Some(turn) = turn {
            turn.done.wait();
        }
    }

    /// Go's `Cancel`: stops the running turn and waits for it. With no running turn and
    /// a blocked session, `confirm_stopped` records the user's confirmation that its
    /// leftover processes are stopped and releases only this session's stale lease.
    pub(crate) fn cancel(&self, sid: &str, confirm_stopped: bool) -> Result<(), ApiError> {
        with_store(&self.store, |store| store.session(sid))?;
        let turn = self.state().turns.get(sid).cloned();
        let Some(turn) = turn.filter(|t| t.running()) else {
            let blocked = with_store(&self.store, |store| store.blocked(sid))?;
            if !blocked {
                return Ok(());
            }
            if self.holding(sid) {
                return Err(conflict(REVIEW_ACTION_RUNNING));
            }
            if !confirm_stopped {
                return Err(conflict(
                    "Stop leftover processes, then repeat cancel with confirm_stopped=true",
                ));
            }
            return self.confirm_stopped(sid);
        };
        self.signal(sid, &turn)?;
        turn.done.wait();
        Ok(())
    }

    /// Tells a turn to stop, without waiting for its end.
    fn signal(&self, sid: &str, turn: &Turn) -> Result<(), ApiError> {
        let ended = lock(&turn.ended);
        if *ended {
            return Ok(());
        }
        let saved = with_store(&self.store, |store| {
            store.update_session_status(sid, "cancelling")
        });
        // Cancelling the context stops the player and kills its process tree, also when the
        // status could not be saved: the agent must not go on then.
        turn.ctx.cancel();
        saved
    }

    /// Go's `confirmStopped`: unblocks the session, checking everything again under
    /// the start lock: another confirmation, or even a new turn, may have come first.
    fn confirm_stopped(&self, sid: &str) -> Result<(), ApiError> {
        let _start = lock(&self.start_mu);
        let turn = self.state().turns.get(sid).cloned();
        if let Some(turn) = &turn {
            if turn.running() {
                return Err(conflict("A new turn is already running in this session"));
            }
            if !turn.returned.is_cancelled() {
                return Err(conflict(
                    "The agent is still stopping. Wait and try again. If it never stops, restart Orchestra, then confirm.",
                ));
            }
        }
        if self.holding(sid) {
            return Err(conflict(REVIEW_ACTION_RUNNING)); // its cleanup is still to come
        }
        if !with_store(&self.store, |store| store.blocked(sid))? {
            return Ok(()); // not blocked: another confirmation came first
        }
        let session = with_store(&self.store, |store| store.session(sid))?;
        let folder = self.folder_of(&session)?;
        if fs::metadata(&folder).is_ok_and(|m| m.is_dir()) {
            let dir = gopath::join(Style::NATIVE, &folder, ".orchestra");
            let writer =
                LockManager::new(&dir).map_err(|err| ApiError::Internal(err.to_string()))?;
            if let Some(current) = writer.current_lock() {
                let agent = match current.get("agent_id") {
                    Some(Value::String(agent)) => agent.as_str(),
                    _ => "",
                };
                let task = matches!(current.get("task_id"), Some(Value::String(t)) if t == sid);
                // A failed turn keeps a session- lease and a failed Verify a review- one.
                if task && (agent.starts_with("session-") || agent.starts_with("review-")) {
                    writer
                        .release(agent, false)
                        .map_err(|err| ApiError::Internal(err.to_string()))?;
                }
            }
        }
        let status = if closed_status(&session.status) {
            session.status.as_str()
        } else {
            "cancelled"
        };
        // On failure the session stays blocked, so the user can confirm again.
        with_store(&self.store, |store| store.end_turn(sid, status, true))?;
        self.release(sid);
        self.publish(
            sid,
            &event(
                NOTICE,
                vec![(
                    "message",
                    Value::String("User confirmed leftover processes are stopped.".to_owned()),
                )],
            ),
        )
        .map(drop)
    }

    /// Go's `Answer`: resolves a pending permission request of the running turn. The
    /// player's answer may block (Codex's app server writes to its stdin). The session
    /// is `running` again only when no other request is open (Go: after any answer).
    pub(crate) fn answer(&self, sid: &str, rid: &str, allow: bool) -> Result<(), ApiError> {
        with_store(&self.store, |store| store.session(sid))?;
        let (player, turn) = {
            let mut state = self.state();
            let player = state.players.get(sid).cloned();
            let turn = state.turns.get(sid).cloned();
            let request = state
                .permissions
                .get_mut(sid)
                .and_then(|requests| requests.get_mut(rid));
            match (player, request) {
                (Some(player), Some(request)) if *request == Request::Pending => {
                    *request = Request::Answering;
                    (player, turn)
                }
                _ => {
                    return Err(conflict(
                        "Permission request is not pending in this session",
                    ));
                }
            }
        };
        if let Err(err) = player.answer_permission(rid, allow) {
            self.after_answer(sid, rid, &player, false);
            return Err(ApiError::Internal(err.to_string()));
        }
        let answered = event(
            "permission.answered",
            vec![
                ("request_id", Value::String(rid.to_owned())),
                ("allow", Value::Bool(allow)),
            ],
        );
        // Go holds the turn's lock until the answer is published.
        let ended = turn.as_ref().map(|turn| lock(&turn.ended));
        let still_waiting = self.after_answer(sid, rid, &player, true);
        // Neither over the final status nor over `cancelling` (Go: over the latter).
        let going_on = ended.as_ref().is_some_and(|ended| !**ended)
            && turn.as_ref().is_some_and(|turn| !turn.ctx.is_cancelled());
        if going_on && !still_waiting {
            with_store(&self.store, |store| {
                store.update_session_status(sid, "running")
            })?;
        }
        let result = self.publish(sid, &answered).map(drop);
        drop(ended);
        result
    }

    /// Closes a request that `player` was given an answer to, or opens it again if that
    /// failed; true if the session still has an open request. A turn that ended meanwhile
    /// took its requests with it, and the next turn's (which has another player) stay as
    /// they are.
    fn after_answer(&self, sid: &str, rid: &str, player: &Arc<dyn Player>, answered: bool) -> bool {
        let mut state = self.state();
        let same = state
            .players
            .get(sid)
            .is_some_and(|current| Arc::ptr_eq(current, player));
        let Some(requests) = state.permissions.get_mut(sid).filter(|_| same) else {
            return false;
        };
        if let Some(request) = requests.get_mut(rid) {
            if !answered {
                *request = Request::Pending;
            } else if *request == Request::Answering {
                requests.remove(rid); // not one that the agent made again with this id
            }
        }
        !requests.is_empty()
    }

    /// Refuses new turns and runs, tells all running ones to stop, then waits for the turns'
    /// cleanup (Go's `Close` stopped and waited for one turn after the other). Run
    /// coordinators end as background jobs. The app drops subscribers itself. It blocks.
    pub(crate) fn close(&self) {
        let running: Vec<(String, Arc<Turn>)> = {
            let _start = lock(&self.start_mu);
            let mut state = self.state();
            state.closed = true;
            self.closing.stop();
            for run in state.runs.values() {
                run.cancel(); // run coordinators cancel their own turns
            }
            state
                .turns
                .iter()
                .filter(|(_, t)| t.running())
                .map(|(sid, turn)| (sid.clone(), Arc::clone(turn)))
                .collect()
        };
        for (sid, turn) in &running {
            if let Err(err) = self.signal(sid, turn) {
                self.log(&format!(
                    "orchestra app: cancelling session {sid} at shutdown: {err}"
                ));
            }
        }
        for (_, turn) in &running {
            turn.done.wait();
        }
    }

    /// Whether the session has a cached player (tests).
    #[cfg(test)]
    pub(crate) fn has_player(&self, sid: &str) -> bool {
        self.state().players.contains_key(sid)
    }

    /// Whether `rid` is pending in the session (tests).
    #[cfg(test)]
    pub(crate) fn pending(&self, sid: &str, rid: &str) -> bool {
        self.state()
            .permissions
            .get(sid)
            .is_some_and(|requests| requests.get(rid) == Some(&Request::Pending))
    }

    /// The cleanup error the session's last turn kept (tests).
    #[cfg(test)]
    pub(crate) fn cleanup_error(&self, sid: &str) -> Option<String> {
        let turn = self.state().turns.get(sid).cloned()?;
        lock(&turn.cleanup_err).clone()
    }
}

impl Snapshots for Manager {
    fn take(&self, sid: &str) -> Option<(Map, i64)> {
        self.snapshot(sid)
    }

    fn committed(&self, sid: &str, rev: i64) {
        let mut state = self.state();
        if state.players.contains_key(sid) {
            state.snap_rev.insert(sid.to_owned(), rev);
        }
    }
}

mod change;
mod folders;
mod gitsettings;
mod hold;
mod isolated;
mod jobs;
mod remove;
mod review;
mod runs;
mod turn;
mod verify;

use folders::resolve_loose;
pub(crate) use folders::{open_runtime_lock, overlaps, within};
use hold::REVIEW_ACTION_RUNNING;
pub(super) use jobs::Jobs;
use review::PrCommand;
pub(crate) use runs::RunRequest;
use turn::TurnJob;
use verify::{DEFAULT_VERIFY_TIME, VerifyRunner};

#[cfg(test)]
#[path = "manager_tests.rs"]
pub(crate) mod tests;
