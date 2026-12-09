//! The status report (Go: `Status` and `GitInfo`), which `orchestra status --json`
//! prints with Python's key order.

use crate::core::bus::event_value;
use crate::core::model::{AgentEvent, Map, State};
use crate::core::pyjson::Value;

/// The `git` block of the status report (Go: `GitInfo`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitInfo {
    /// The current branch, or "unknown".
    pub branch: String,
    /// The short HEAD commit, or "unknown".
    pub head_sha: String,
    /// Whether nothing has changed.
    pub is_clean: bool,
    /// How many files changed.
    pub changed_count: usize,
}

/// The status report (Go: `Status`).
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    /// The daemon's state.
    pub state: State,
    /// Whether an unexpired writer lock is held.
    pub is_locked: bool,
    /// The lock file's content, expired or not (`None`: no usable lock file).
    pub active_lock: Option<Map>,
    /// The repository's state, or `None` outside a git work tree.
    pub git: Option<GitInfo>,
    /// The newest event.
    pub latest_event: Option<AgentEvent>,
}

impl Status {
    /// The value Go's encoder reads from the struct: `state`, `is_locked`,
    /// `active_lock`, `git` and `latest_event` in that order, `None` as `null`. Write it
    /// with [`crate::core::pyjson::marshal_indent`] for `orchestra status --json`.
    pub fn to_value(&self) -> Value {
        let active_lock = self.active_lock.as_ref().map_or(Value::Null, |lock| {
            // A map: its keys come sorted, as Go writes a map.
            Value::Object(
                lock.iter()
                    .map(|(key, value)| (key.clone(), Value::from(value)))
                    .collect(),
            )
        });
        let git = self.git.as_ref().map_or(Value::Null, |g| {
            Value::Object(vec![
                ("branch".to_owned(), Value::String(g.branch.clone())),
                ("head_sha".to_owned(), Value::String(g.head_sha.clone())),
                ("is_clean".to_owned(), Value::Bool(g.is_clean)),
                (
                    "changed_count".to_owned(),
                    Value::Int(i64::try_from(g.changed_count).unwrap_or(i64::MAX)),
                ),
            ])
        });
        Value::Object(vec![
            (
                "state".to_owned(),
                Value::String(self.state.as_str().to_owned()),
            ),
            ("is_locked".to_owned(), Value::Bool(self.is_locked)),
            ("active_lock".to_owned(), active_lock),
            ("git".to_owned(), git),
            (
                "latest_event".to_owned(),
                self.latest_event.as_ref().map_or(Value::Null, event_value),
            ),
        ])
    }
}
