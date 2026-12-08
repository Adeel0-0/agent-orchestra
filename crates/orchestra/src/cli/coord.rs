//! What `status`, `claim` and `release` need from Go's `internal/daemon`: `New` (only
//! the folders it opens), `GetStatus`, `Claim` and `Release`. They are copied here so
//! that the CLI doesn't wait for the daemon port; once `daemon` lands, these can call it
//! instead (same steps, same order).

use std::fmt;

use orchestra_platform::gopath::{self, Style};

use crate::core::bus::{EmitError, EventBus, LockError, LockManager};
use crate::core::config::{Config, PathError, go_abs};
use crate::core::model::{self, AgentEvent, EventType, Map, State};
use crate::core::pyjson;
use crate::gitsync;
use crate::gojson;

/// Why `claim` or `release` failed after taking or releasing the lock.
#[derive(Debug)]
pub(crate) enum CoordError {
    /// The lock couldn't be changed.
    Lock(LockError),
    /// The event couldn't be written.
    Emit(EmitError),
}

impl fmt::Display for CoordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lock(err) => err.fmt(f),
            Self::Emit(err) => err.fmt(f),
        }
    }
}

/// The `git` block of the status report (Go: `daemon.GitInfo`).
pub(crate) struct GitInfo {
    pub(crate) branch: String,
    pub(crate) head_sha: String,
    pub(crate) is_clean: bool,
    pub(crate) changed_count: usize,
}

/// The status report (Go: `daemon.Status`).
pub(crate) struct Status {
    pub(crate) state: State,
    pub(crate) is_locked: bool,
    pub(crate) active_lock: Option<Map>,
    pub(crate) git: Option<GitInfo>,
    pub(crate) latest_event: Option<AgentEvent>,
}

impl Status {
    /// The report as Go's encoder writes the struct: its fields in order.
    pub(crate) fn to_value(&self) -> pyjson::Value {
        use pyjson::Value as V;
        let git = self.git.as_ref().map_or(V::Null, |g| {
            V::Object(vec![
                ("branch".into(), V::String(g.branch.clone())),
                ("head_sha".into(), V::String(g.head_sha.clone())),
                ("is_clean".into(), V::Bool(g.is_clean)),
                (
                    "changed_count".into(),
                    V::Int(i64::try_from(g.changed_count).unwrap_or(i64::MAX)),
                ),
            ])
        });
        V::Object(vec![
            ("state".into(), V::String(self.state.as_str().to_owned())),
            ("is_locked".into(), V::Bool(self.is_locked)),
            (
                "active_lock".into(),
                self.active_lock.as_ref().map_or(V::Null, |lock| {
                    V::from(&gojson::Value::Object(lock.clone()))
                }),
            ),
            ("git".into(), git),
            (
                "latest_event".into(),
                self.latest_event
                    .as_ref()
                    .map_or(V::Null, crate::core::bus::event_value),
            ),
        ])
    }
}

/// Go's `daemon.New` followed by `GetStatus`: opens the event log, then the lock, in
/// the absolute workspace's orchestra folder, and reports the state (always
/// `IDLE_CLEAN` for a daemon that hasn't ticked), the lock, the newest event and, in a
/// Git work tree, the branch and changes.
///
/// # Errors
///
/// [`PathError`] if the folder can't be made absolute or created.
pub(crate) fn status(cfg: &Config) -> Result<Status, PathError> {
    let root = go_abs(&cfg.workspace_root)?;
    let dir = gopath::join(Style::NATIVE, &root, &cfg.orchestra_dir);
    let bus = EventBus::new(&dir)?;
    let locks = LockManager::new(&dir)?;
    let git = gitsync::Engine::new(&root);
    let mut st = Status {
        state: State::IdleClean,
        is_locked: locks.is_locked(),
        active_lock: locks.current_lock(),
        git: None,
        latest_event: bus.latest(),
    };
    if git.is_git_repo() {
        let g = git.status();
        st.git = Some(GitInfo {
            changed_count: g.changed_files.len(),
            branch: g.branch,
            head_sha: g.head_sha,
            is_clean: g.is_clean,
        });
    }
    Ok(st)
}

/// Acquires the writer lock and emits `AGENT_CLAIM` (Go: `daemon.Claim`). `Ok(false)`
/// when another agent holds it.
pub(crate) fn claim(
    locks: &LockManager,
    bus: &EventBus,
    task_id: &str,
    agent: &str,
    scope: &str,
    lease: i64,
    force: bool,
) -> Result<bool, CoordError> {
    if !locks
        .acquire(task_id, agent, scope, lease, force)
        .map_err(CoordError::Lock)?
    {
        return Ok(false);
    }
    let payload = Map::from([
        (
            "task_id".to_owned(),
            gojson::Value::String(task_id.to_owned()),
        ),
        ("scope".to_owned(), gojson::Value::String(scope.to_owned())),
    ]);
    bus.emit(EventType::AgentClaim.as_str(), agent, payload)
        .map_err(CoordError::Emit)?;
    Ok(true)
}

/// What `release` did (Go: `daemon.ReleaseResult`).
pub(crate) struct ReleaseResult {
    pub(crate) released: bool,
    pub(crate) holding_agent: String,
    pub(crate) task_id: String,
}

/// Releases the writer lock and emits `HANDOFF_REQUEST` carrying the lock as it was
/// just before release (`released_lock`, or null) (Go: `daemon.Release`).
pub(crate) fn release(
    locks: &LockManager,
    bus: &EventBus,
    agent: &str,
    status: &str,
    summary: &str,
    force: bool,
) -> Result<ReleaseResult, CoordError> {
    let current = locks.current_lock();
    let mut res = ReleaseResult {
        released: false,
        holding_agent: agent.to_owned(),
        task_id: "unknown".to_owned(),
    };
    if let Some(lock) = &current {
        res.holding_agent = model::py_str(lock, "agent_id", "");
        res.task_id = model::py_str(lock, "task_id", "");
    }
    if !locks.release(agent, force).map_err(CoordError::Lock)? {
        return Ok(res);
    }
    res.released = true;
    let source = if agent.is_empty() { "unknown" } else { agent };
    let payload = Map::from([
        (
            "task_id".to_owned(),
            gojson::Value::String(res.task_id.clone()),
        ),
        (
            "status".to_owned(),
            gojson::Value::String(status.to_owned()),
        ),
        (
            "summary".to_owned(),
            gojson::Value::String(summary.to_owned()),
        ),
        (
            "released_lock".to_owned(),
            current.map_or(gojson::Value::Null, gojson::Value::Object),
        ),
    ]);
    bus.emit(EventType::HandoffRequest.as_str(), source, payload)
        .map_err(CoordError::Emit)?;
    Ok(res)
}
