//! The conductor (Go: `internal/daemon`, Python's `orchestra/daemon.py`): it reads
//! handoff events from a persisted cursor and runs verify, commit and push once per
//! handoff that the policy approves. A dirty tree on its own never triggers anything.
//!
//! Event names, payload keys and texts are Go's word for word: they go into
//! `events.jsonl`, which Go and Rust both read. Go's `Start` takes a context; here a
//! [`StopSignal`] plays its part and the loop blocks the calling thread.

mod coordination;
mod cursor;
mod handoff;
mod status;

pub use handoff::new_git;
pub use status::{GitInfo, Status};

use std::fmt;
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::time::Duration;

use orchestra_platform::gopath::{self, Style};
use orchestra_platform::lock::{DaemonLock, DaemonLockError};

use crate::core::bus::{
    EmitError, EventBus, LockError, LockManager, StopSignal, go_remove, retry_sharing,
};
use crate::core::config::{self, Config, PathError, go_abs, is_not_exist};
use crate::core::model::{self, AgentEvent, EventType, HandoffPayload, Map, State};
use crate::core::policy;
use crate::gitsync::{self, Snapshot};
use crate::gojson::Value;
use crate::runner::{Command, Options, Runner};
use crate::watcher::{self, Watcher};

use coordination::Workspace;

/// The agent name the daemon claims the lock and emits events as (Go:
/// `orchestraAgent`).
const ORCHESTRA_AGENT: &str = "orchestra";

/// Why a sync stops when the work tree is no longer the one handed off.
const TREE_CHANGED: &str = "the work tree changed after the handoff";

/// Go's `ErrDaemonRunning` text, word for word: the CLI prints it after `[FAILED] `.
const DAEMON_RUNNING: &str = "Another Orchestra daemon is already running in this workspace.";

/// The shipping policy (Go: the `ShouldShip` field): the handoff and the lock it
/// released. Go passes a `nil` map when the event carries no lock object; that is an
/// empty map here, which the policy treats the same way.
pub type ShipPolicy = Box<dyn FnMut(&HandoffPayload, &Map) -> bool + Send>;

/// One workspace's state machine (Go: `Daemon`).
pub struct Daemon {
    /// The configuration it was made from; tests may change it.
    pub config: Config,
    /// The workspace root, absolute.
    pub root: String,
    /// The `.orchestra` folder: `root` joined with `orchestra_dir`.
    pub dir: String,
    /// The event log.
    pub bus: EventBus,
    /// The writer lock.
    pub locks: LockManager,
    /// Runs the pipeline commands in `root`.
    pub runner: Runner,
    /// Runs git in `root`.
    pub git: gitsync::Engine,
    /// The current state.
    pub state: State,
    /// The shipping policy, [`policy::should_ship`] by default; tests may wrap it to
    /// observe its inputs.
    pub should_ship: ShipPolicy,
    cursor_file: String,
    cursor: i64,
}

impl fmt::Debug for Daemon {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Daemon")
            .field("config", &self.config)
            .field("root", &self.root)
            .field("dir", &self.dir)
            .field("state", &self.state)
            .field("cursor", &self.cursor)
            .finish_non_exhaustive()
    }
}

/// Why a daemon operation failed. The text is Go's error text.
#[derive(Debug)]
pub enum DaemonError {
    /// A folder or file operation: making the root absolute, creating `.orchestra`,
    /// reading `events.jsonl`, or writing the cursor (`open …`, `rename <old> <new>: …`).
    Path(PathError),
    /// An event couldn't be written.
    Emit(EmitError),
    /// The writer lock's guard failed.
    Lock(LockError),
    /// An ignore pattern can't be compiled (Go's `watcher.New` panics there).
    Pattern(watcher::PatternError),
    /// The watcher couldn't start.
    Watch(watcher::StartError),
    /// Another daemon holds `.orchestra/daemon.lock` (Go: `ErrDaemonRunning`).
    Running,
    /// `.orchestra/daemon.lock` couldn't be opened or locked for another reason.
    DaemonLock(DaemonLockError),
}

impl fmt::Display for DaemonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Path(err) => err.fmt(f),
            Self::Emit(err) => err.fmt(f),
            Self::Lock(err) => err.fmt(f),
            Self::Pattern(err) => err.fmt(f),
            Self::Watch(err) => err.fmt(f),
            Self::Running => f.write_str(DAEMON_RUNNING),
            Self::DaemonLock(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for DaemonError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Path(err) => Some(err),
            Self::Emit(err) => Some(err),
            Self::Lock(err) => Some(err),
            Self::Pattern(err) => Some(err),
            Self::Watch(err) => Some(err),
            Self::Running => None,
            Self::DaemonLock(err) => Some(err),
        }
    }
}

impl From<PathError> for DaemonError {
    fn from(err: PathError) -> Self {
        Self::Path(err)
    }
}

impl From<EmitError> for DaemonError {
    fn from(err: EmitError) -> Self {
        Self::Emit(err)
    }
}

impl From<LockError> for DaemonError {
    fn from(err: LockError) -> Self {
        Self::Lock(err)
    }
}

impl Daemon {
    /// Opens the workspace from `cfg` and loads the event cursor (Go: `New`).
    ///
    /// # Errors
    ///
    /// [`DaemonError::Path`] if the root can't be made absolute or the `.orchestra`
    /// folder can't be created.
    pub fn new(cfg: Config) -> Result<Self, DaemonError> {
        let root = go_abs(&cfg.workspace_root)?;
        let dir = gopath::join(Style::NATIVE, &root, &cfg.orchestra_dir);
        let bus = EventBus::new(&dir)?;
        let locks = LockManager::new(&dir)?;
        let cursor_file = gopath::join(Style::NATIVE, &dir, "daemon_cursor.json");
        let cursor = load_cursor(&cursor_file, &bus);
        Ok(Self {
            runner: Runner::new(&root),
            git: new_git(&cfg),
            config: cfg,
            root,
            dir,
            bus,
            locks,
            state: State::IdleClean,
            should_ship: Box::new(policy::should_ship),
            cursor_file,
            cursor,
        })
    }

    /// Writes `daemon_cursor.json` through a temporary file created fresh, so a link
    /// planted there is never followed (Go: `SaveCursor`). Windows sharing refusals on
    /// the temporary file's removal and on the rename are retried briefly, as in Go.
    ///
    /// # Errors
    ///
    /// [`DaemonError::Path`] with Go's text: `remove <tmp>: …`, `open <tmp>: …`,
    /// `write <tmp>: …` or `rename <tmp> <file>: …`. It stops `start` and `tick`.
    pub fn save_cursor(&self) -> Result<(), DaemonError> {
        let stem = self
            .cursor_file
            .strip_suffix(".json")
            .unwrap_or(&self.cursor_file);
        let tmp = format!("{stem}.tmp");
        write_new_file(&tmp, format!("{{\"offset\": {}}}", self.cursor).as_bytes())?;
        retry_sharing(|| fs::rename(&tmp, &self.cursor_file)).map_err(|err| {
            // Go's `LinkError` text: `rename <old> <new>: <message>`.
            PathError::new("rename", &format!("{tmp} {}", self.cursor_file), err)
        })?;
        Ok(())
    }

    /// Opens `.orchestra/daemon.lock` and takes its OS lock without waiting (Go:
    /// `lockDaemon`). The lock is held until the returned value is dropped.
    fn lock_daemon(&self) -> Result<DaemonLock, DaemonError> {
        DaemonLock::take(Path::new(&self.dir)).map_err(|err| match err {
            DaemonLockError::Held => DaemonError::Running,
            other => DaemonError::DaemonLock(other),
        })
    }

    /// Reports the current state (Go: `GetStatus`).
    pub fn get_status(&self) -> Status {
        let mut st = Status {
            state: self.state,
            is_locked: self.locks.is_locked(),
            active_lock: self.locks.current_lock(),
            git: None,
            latest_event: self.bus.latest(),
        };
        if self.git.is_git_repo() {
            let g = self.git.status();
            st.git = Some(GitInfo {
                branch: g.branch,
                head_sha: g.head_sha,
                is_clean: g.is_clean,
                changed_count: g.changed_files.len(),
            });
        }
        st
    }

    /// Consumes new events (a handoff may run the pipeline), then refreshes the state
    /// (Go: `Tick`).
    ///
    /// # Errors
    ///
    /// The log can't be read, the cursor can't be saved, a skip event can't be written,
    /// or the lock's guard fails. Events after the one that failed are not handled; the
    /// cursor has already moved past them, as in Go.
    pub fn tick(&mut self) -> Result<Status, DaemonError> {
        // A log that shrank (truncated or rotated) would make `read_from` restart at 0
        // and replay every old handoff; resume at its new end instead.
        let end = self.bus.end_offset();
        if self.cursor > end {
            self.cursor = end;
            self.save_cursor()?;
        }
        let (events, next) = self.bus.read_from(self.cursor)?;
        if next != self.cursor {
            // Advance before handling, so a crash mid-pipeline never re-ships the same
            // handoff.
            self.cursor = next;
            self.save_cursor()?;
        }
        for evt in events {
            self.handle_event(evt)?;
        }

        if self.locks.is_locked() {
            self.state = State::WriterActive;
        } else if matches!(self.state, State::Error | State::PausedCheckpoint) {
            // Held until the next writer claims.
        } else {
            // A dirty tree is only reported. Nothing ships without a handoff event.
            let dirty = self.git.is_git_repo() && !self.git.status().is_clean;
            self.state = if dirty {
                State::ReadyNeedsVerify
            } else {
                State::IdleClean
            };
        }
        Ok(self.get_status())
    }

    fn handle_event(&mut self, evt: AgentEvent) -> Result<(), DaemonError> {
        if evt.event_type != EventType::HandoffRequest {
            return Ok(());
        }
        let mut data = evt.payload;
        let handed_off = handoff::snapshot_of(&data);
        // Go reads the lock with a type assertion; anything but an object is nil. It is
        // moved out, not copied: `HandoffFromDict` doesn't read it.
        let released = match data.remove("released_lock").as_mut() {
            Some(Value::Object(lock)) => std::mem::take(lock),
            _ => Map::new(),
        };
        data.insert("agent_id".to_owned(), Value::String(evt.source_agent));
        data.insert("timestamp".to_owned(), Value::Number(evt.timestamp));
        let handoff = model::handoff_from_dict(data);

        if !(self.should_ship)(&handoff, &released) {
            if handoff.status == "paused" {
                self.state = State::PausedCheckpoint;
            }
            return self.emit_skipped(&handoff, "policy");
        }

        // Hold the writer lock so no agent starts editing while we verify and commit.
        let ok = self.locks.acquire(
            &handoff.task_id,
            ORCHESTRA_AGENT,
            "handoff pipeline",
            self.config.lock_lease_seconds,
            false,
        )?;
        if !ok {
            return self.emit_skipped(&handoff, "writer_active");
        }
        // Go's `defer d.Locks.Release(orchestraAgent, false)`, which also runs if the
        // pipeline panics.
        let _release = ReleaseOnDrop(self.locks.clone());
        // Ship only the work this handoff handed off (S01): the tree the agent released
        // must still be the tree that would be committed, at the same HEAD. A later
        // writer's work, an edit made without a claim, or a commit made since all change
        // it.
        if !self.git.is_git_repo() {
            self.run_pipeline(None);
            return Ok(());
        }
        let Some(want) = handed_off else {
            return self.emit_skipped(&handoff, "tree_unknown");
        };
        let Some(got) = self.git.snapshot() else {
            return self.emit_skipped(&handoff, "tree_unreadable");
        };
        if got != want {
            return self.emit_skipped(&handoff, "tree_changed");
        }
        self.run_pipeline(Some(&want));
        Ok(())
    }

    fn emit_skipped(&self, h: &HandoffPayload, reason: &str) -> Result<(), DaemonError> {
        self.bus.emit(
            EventType::CustomEvent.as_str(),
            ORCHESTRA_AGENT,
            Map::from([
                text_member("action", "handoff_skipped"),
                text_member("reason", reason),
                text_member("task_id", &h.task_id),
                text_member("status", &h.status),
            ]),
        )?;
        Ok(())
    }

    /// Go's `emit`: errors are ignored.
    fn emit(&self, t: EventType, payload: Map) {
        let _ = self.bus.emit(t.as_str(), ORCHESTRA_AGENT, payload);
    }

    /// Verifies, commits, syncs and runs the post-sync hook (Go: `RunPipeline`). A
    /// failure sets [`State::Error`] and runs `on_error_command` once; nothing re-runs
    /// on later ticks. With no `verify_command` it does nothing and returns `true`.
    /// `handed_off` is the work the handoff recorded: only that tree, at that HEAD, is
    /// committed and pushed (`None` outside a Git workspace).
    pub fn run_pipeline(&mut self, handed_off: Option<&Snapshot>) -> bool {
        let verify = config::command_text(&self.config.pipeline.verify_command).to_owned();
        if verify.is_empty() {
            return true;
        }
        self.state = State::Verifying;
        self.emit(
            EventType::VerificationStarted,
            Map::from([text_member("command", &verify)]),
        );
        let res = self
            .runner
            .run(&Command::shell(&verify), &Options::default());
        self.emit(EventType::VerificationResult, res.payload());
        if !res.success {
            self.fail_pipeline();
            return false;
        }

        self.state = State::Syncing;
        if self.config.git.enabled && self.git.is_git_repo() && !self.execute_git_sync(handed_off) {
            self.fail_pipeline();
            return false;
        }
        let post = config::command_text(&self.config.pipeline.post_sync_command).to_owned();
        if !post.is_empty() {
            let _ = self.runner.run(&Command::shell(&post), &Options::default());
        }
        self.state = State::IdleClean;
        true
    }

    fn fail_pipeline(&mut self) {
        self.state = State::Error;
        let cmd = config::command_text(&self.config.pipeline.on_error_command).to_owned();
        if !cmd.is_empty() {
            let _ = self.runner.run(&Command::shell(&cmd), &Options::default());
        }
    }

    fn sync_failed(&self, step: &str, err: &str) -> bool {
        self.emit(
            EventType::GitSyncFailed,
            Map::from([text_member("step", step), text_member("error", err)]),
        );
        false
    }

    /// Stops at the first failing step and emits `GIT_SYNC_FAILED` naming it (Go:
    /// `executeGitSync`).
    fn execute_git_sync(&mut self, want: Option<&Snapshot>) -> bool {
        let cfg = self.config.git.clone();
        // The pushing steps would refuse a misread name, but only after the commit;
        // check them all before anything is staged.
        if cfg.auto_push {
            let mut names = vec![("remote", &cfg.remote), ("branch", &cfg.main_branch)];
            names.extend(cfg.sync_branches.iter().map(|b| ("branch", b)));
            for (kind, value) in names {
                let msg = gitsync::name_error(kind, value);
                if !msg.is_empty() {
                    return self.sync_failed("config", &msg);
                }
            }
        }
        let st = self.git.status();
        if st.branch != cfg.main_branch {
            let msg = format!(
                "checked out '{}', expected '{}'",
                st.branch, cfg.main_branch
            );
            return self.sync_failed("branch", &msg);
        }

        // Verification ran without the agents' lock, and must not change what would be
        // committed: the tree must still be the one handed off.
        if let Some(want) = want {
            let Some(got) = self.git.snapshot() else {
                let msg = format!("could not read the work tree: {}", self.git.last_error);
                return self.sync_failed("tree", &msg);
            };
            if got != *want {
                return self.sync_failed("tree", &self.tree_changed(TREE_CHANGED, &got, want));
            }
        }

        if !st.is_clean && cfg.auto_commit && !self.commit_handoff(&cfg.commit_prefix, want) {
            return false;
        }

        // Everything below publishes the commit, so it only runs when pushing.
        if cfg.auto_push {
            if !self.git.fetch(&cfg.remote) {
                return self.sync_failed("fetch", &self.git.last_error);
            }
            if !self
                .git
                .rebase(&format!("{}/{}", cfg.remote, cfg.main_branch))
            {
                return self.sync_failed("rebase", &self.git.last_error);
            }
            if !self.git.push(&cfg.remote, &cfg.main_branch) {
                return self.sync_failed("push", &self.git.last_error);
            }
            for branch in &cfg.sync_branches {
                if !self
                    .git
                    .fast_forward_branch(branch, &cfg.main_branch, &cfg.remote)
                {
                    return self.sync_failed(&format!("sync:{branch}"), &self.git.last_error);
                }
            }
        }

        let synced = if cfg.auto_push {
            cfg.sync_branches
                .iter()
                .map(|b| Value::String(b.clone()))
                .collect()
        } else {
            Vec::new()
        };
        self.emit(
            EventType::GitSynced,
            Map::from([
                text_member("main_branch", &cfg.main_branch),
                ("synced_branches".to_owned(), Value::Array(synced)),
                ("pushed".to_owned(), Value::Bool(cfg.auto_push)),
            ]),
        );
        true
    }

    /// Stages everything and commits it if it is exactly the work handed off (Go: the
    /// commit step of `executeGitSync`). `false` once a failure was emitted.
    fn commit_handoff(&mut self, prefix: &str, want: Option<&Snapshot>) -> bool {
        let msg = format!(
            "{prefix} automated multi-agent handoff sync\n\nVerified by Agent Orchestra pipeline."
        );
        if !self.git.stage_all() {
            return self.sync_failed("stage", &self.git.last_error);
        }
        if let Some(want) = want {
            let staged = self.git.staged_tree();
            if staged != want.tree {
                let got = Snapshot {
                    head: want.head.clone(),
                    tree: staged,
                };
                return self.sync_failed("tree", &self.tree_changed(TREE_CHANGED, &got, want));
            }
            if staged == self.git.head_tree() {
                return true; // only the runtime folder changed: nothing to commit
            }
        }
        if !self.git.commit(&msg) {
            return self.sync_failed("commit", &self.git.last_error);
        }
        // A commit hook may stage more: the commit must hold exactly the handed-off tree.
        if let Some(want) = want {
            let got = Snapshot {
                head: want.head.clone(),
                tree: self.git.head_tree(),
            };
            if got.tree != want.tree {
                let mut reason =
                    self.tree_changed("the commit changed what was handed off", &got, want);
                if !self.git.undo_commit(&want.head) {
                    reason += "; undoing the commit failed: ";
                    reason += &self.git.last_error;
                }
                return self.sync_failed("tree", &reason);
            }
        }
        self.emit(
            EventType::GitCommitted,
            Map::from([text_member("commit_message", &msg)]),
        );
        true
    }

    fn tree_changed(&self, what: &str, got: &Snapshot, want: &Snapshot) -> String {
        handoff::tree_changed(&self.git, what, got, want)
    }

    fn workspace(&self) -> Workspace<'_> {
        Workspace {
            root: &self.root,
            locks: &self.locks,
            bus: &self.bus,
            coordination_file: self.config.coordination_file.as_deref(),
        }
    }

    /// Emits `TASK_PROGRESS` for paths the watcher reported and checks the coordination
    /// file when it is among them (Go: `OnFilesystemChange`). Paths outside the root
    /// are left out. Errors are ignored, as in Go.
    pub fn on_filesystem_change(&self, paths: &[String]) {
        coordination::on_change(&self.workspace(), paths);
    }

    /// Mirrors the writer named in the coordination file (for example
    /// `docs/coordination.md`) into the lock (Go: `CheckCoordinationFile`). Errors are
    /// ignored, as in Go.
    pub fn check_coordination_file(&self) {
        coordination::check(&self.workspace());
    }

    /// Saves the cursor (so handoffs sent while the daemon is down run on restart),
    /// starts the watcher, and ticks every `interval` until `stop` is given (Go:
    /// `Start`). A stop given before the call still lets the first tick happen, as a
    /// cancelled context does in Go.
    ///
    /// Only one daemon runs per workspace: `start` holds an OS lock on
    /// `.orchestra/daemon.lock` while it runs, and a second `start` fails with
    /// [`DaemonError::Running`] before any tick. The OS frees the lock if the process
    /// dies. [`Daemon::tick`] on its own does not take it. Once locked, `start` reloads
    /// the cursor, which another daemon may have moved since [`Daemon::new`] read it.
    ///
    /// # Errors
    ///
    /// Another daemon runs here, the lock file can't be opened or locked, the cursor
    /// can't be saved, an ignore pattern can't be compiled (Go panics), the watcher
    /// can't start, or a tick fails.
    pub fn start(&mut self, stop: &StopSignal, interval: Duration) -> Result<(), DaemonError> {
        // Dropping it closes the file, which releases the lock; the file stays.
        let _lock = self.lock_daemon()?;
        self.cursor = load_cursor(&self.cursor_file, &self.bus);
        self.save_cursor()?;
        let watch_paths = self.config.watch_paths.clone().unwrap_or_default();
        let ignore = self.config.ignore_patterns.clone().unwrap_or_default();
        let w = Watcher::new(
            &self.root,
            &watch_paths,
            &ignore,
            debounce(self.config.debounce_ms),
        )
        .map_err(DaemonError::Pattern)?;
        let root = self.root.clone();
        let locks = self.locks.clone();
        let bus = self.bus.clone();
        let coordination_file = self.config.coordination_file.clone();
        let running = w
            .start(move |paths| {
                let ws = Workspace {
                    root: &root,
                    locks: &locks,
                    bus: &bus,
                    coordination_file: coordination_file.as_deref(),
                };
                coordination::on_change(&ws, &paths);
            })
            .map_err(DaemonError::Watch)?;
        let result = loop {
            if let Err(err) = self.tick() {
                break Err(err);
            }
            if stop.wait(interval) {
                break Ok(());
            }
        };
        running.stop();
        result
    }
}

/// Where to resume reading `bus` (Go: `loadCursor`): the saved offset when it is usable,
/// otherwise the end of the log, so old handoffs are never replayed. In Go's order: the
/// file is read first, the log's size is asked for only once an offset was found, and
/// read again for the fallback.
fn load_cursor(cursor_file: &str, bus: &EventBus) -> i64 {
    cursor::saved(cursor_file)
        .and_then(|f| cursor::offset(f, bus.end_offset()))
        .unwrap_or_else(|| bus.end_offset())
}

/// Go's `writeNewFile`: writes `data` to a file created fresh at `path`. Whatever is at
/// `path` is removed first (a planted symbolic link, junction or hard link goes, not its
/// target), and the exclusive create refuses anything planted again in between instead of
/// following it. The removal retries Windows sharing refusals.
fn write_new_file(path: &str, data: &[u8]) -> Result<(), PathError> {
    match retry_sharing(|| go_remove(path)) {
        Ok(()) => {}
        Err(err) if is_not_exist(&err) => {}
        Err(err) => return Err(PathError::new("remove", path, err)),
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o644);
    let mut file = options
        .open(path)
        .map_err(|err| PathError::new("open", path, err))?;
    // Rust's `File` can't report an error from closing it (see PORTING.md).
    file.write_all(data)
        .map_err(|err| PathError::new("write", path, err))
}

/// Releases the daemon's lock when dropped.
struct ReleaseOnDrop(LockManager);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        let _ = self.0.release(ORCHESTRA_AGENT, false);
    }
}

/// A `key: "text"` payload member.
fn text_member(key: &str, value: &str) -> (String, Value) {
    (key.to_owned(), Value::String(value.to_owned()))
}

/// Go's `time.Duration(ms) * time.Millisecond`. The product wraps on overflow, as in
/// Go; a zero or negative duration (a timer that fires at once) is zero here.
fn debounce(ms: i64) -> Duration {
    u64::try_from(ms.wrapping_mul(1_000_000)).map_or(Duration::ZERO, Duration::from_nanos)
}

/// Acquires the writer lock for an agent and emits `AGENT_CLAIM` (what `orchestra
/// claim` does; Go: `Claim`). `Ok(false)` when another agent holds the lock.
///
/// # Errors
///
/// [`DaemonError::Lock`] if the lock's guard fails, [`DaemonError::Emit`] if the event
/// can't be written. Go then also returns whether the lock was taken; no caller uses it.
pub fn claim(
    locks: &LockManager,
    bus: &EventBus,
    task_id: &str,
    agent: &str,
    scope: &str,
    lease: i64,
    force: bool,
) -> Result<bool, DaemonError> {
    if !locks.acquire(task_id, agent, scope, lease, force)? {
        return Ok(false);
    }
    bus.emit(
        EventType::AgentClaim.as_str(),
        agent,
        Map::from([text_member("task_id", task_id), text_member("scope", scope)]),
    )?;
    Ok(true)
}

/// What `orchestra release` did (Go: `ReleaseResult`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseResult {
    /// Whether the lock was released.
    pub released: bool,
    /// The agent that held the lock (its `agent_id` as text, "" if missing), or the
    /// asking agent when no lock was held.
    pub holding_agent: String,
    /// The held lock's `task_id` as text ("" if missing), or "unknown".
    pub task_id: String,
    /// A complete handoff in a Git workspace whose tree could not be recorded, so the
    /// daemon will not publish it.
    pub no_snapshot: bool,
}

/// Releases the writer lock and emits `HANDOFF_REQUEST` carrying the lock as it was
/// just before release (`released_lock`, or null) (Go: `Release`). When `agent` doesn't
/// hold the lock and `force` is off, nothing is emitted and `released` is false.
///
/// In a Git workspace, with `git`, a "complete" handoff also records the work handed off
/// before the release: `snapshot`, with HEAD and the tree a commit of everything would
/// record. The daemon ships nothing else.
///
/// # Errors
///
/// [`DaemonError::Lock`] if the lock's guard fails, [`DaemonError::Emit`] if the event
/// can't be written. Go then also returns the result; no caller uses it.
pub fn release(
    locks: &LockManager,
    bus: &EventBus,
    agent: &str,
    status: &str,
    summary: &str,
    force: bool,
    git: Option<&mut gitsync::Engine>,
) -> Result<ReleaseResult, DaemonError> {
    // Only a complete handoff can ship, so only it is fingerprinted.
    let mut snapshot = None;
    let mut no_snapshot = false;
    if let Some(git) = git
        && status == "complete"
        && git.is_git_repo()
    {
        snapshot = git.snapshot();
        no_snapshot = snapshot.is_none();
    }
    let current = locks.current_lock();
    let mut res = ReleaseResult {
        released: false,
        holding_agent: agent.to_owned(),
        task_id: "unknown".to_owned(),
        no_snapshot: false,
    };
    if let Some(lock) = &current {
        res.holding_agent = model::py_str(lock, "agent_id", "");
        res.task_id = model::py_str(lock, "task_id", "");
    }
    if !locks.release(agent, force)? {
        return Ok(res);
    }
    res.released = true;
    res.no_snapshot = no_snapshot;
    let source = if agent.is_empty() { "unknown" } else { agent };
    let mut payload = Map::from([
        text_member("task_id", &res.task_id),
        text_member("status", status),
        text_member("summary", summary),
        ("released_lock".to_owned(), lock_or_null(current)),
    ]);
    payload.extend(snapshot.map(handoff::snapshot_member));
    bus.emit(EventType::HandoffRequest.as_str(), source, payload)?;
    Ok(res)
}

/// Go's `lockOrNil`: the lock as an object, or null.
fn lock_or_null(lock: Option<Map>) -> Value {
    lock.map_or(Value::Null, Value::Object)
}

#[cfg(test)]
#[path = "daemon_tests.rs"]
mod tests;
