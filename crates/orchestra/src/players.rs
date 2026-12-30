//! The contract every agent backend follows (Go: `internal/players`).
//!
//! A player wraps one backend. Whatever the backend speaks, it emits the same small set
//! of events, so the app server and the transcript store never need to know which model
//! is behind a session.
//!
//! CLI players are split in two: a [`Mapper`] turns one parsed JSON line from the CLI
//! into zero or more events and does no I/O (so it is tested against recorded fixtures),
//! and [`CliPlayer`] runs the CLI as a streaming process and feeds every line to a
//! mapper. [`CodexAppPlayer`] speaks Codex's JSON-RPC app server instead.
//!
//! Players block: the app server runs [`Player::send`] on a blocking thread and waits
//! for it with [`await_send`].

mod antigravity;
mod claude;
mod cleanup;
mod cliplayer;
mod codex;
mod codexapp;
mod context;
mod jsonvalues;
mod mapper;
pub mod offer;
pub mod registry;

use std::fmt;

pub use antigravity::{
    ANTIGRAVITY_DISPLAY_NAME, ANTIGRAVITY_EXECUTABLE, ANTIGRAVITY_ID, ANTIGRAVITY_INSTALL_HINT,
    ANTIGRAVITY_LOGIN_HINT, AntigravityBackend, AntigravityMapper, new_antigravity,
};
pub use claude::{
    CLAUDE_DISPLAY_NAME, CLAUDE_EXECUTABLE, CLAUDE_ID, CLAUDE_INSTALL_HINT, CLAUDE_LOGIN_CHECK,
    CLAUDE_LOGIN_HINT, ClaudeBackend, ClaudeMapper, new_claude,
};
pub use cleanup::{CleanupError, SEND_STOP_TIMEOUT, SendError, await_send};
pub use cliplayer::{CliBackend, CliPlayer, CliProcess, CommandError, StartFailure, StartFn};
pub use codex::{
    CODEX_DISPLAY_NAME, CODEX_EXECUTABLE, CODEX_ID, CODEX_INSTALL_HINT, CODEX_LOGIN_CHECK,
    CODEX_LOGIN_HINT, CodexBackend, CodexMapper, display_command, new_codex,
};
pub use codexapp::{CodexAppPlayer, DialFn, RpcConn, new_codex_app, new_codex_player};
pub use context::Context;
pub use jsonvalues::{dumps_json, py_str};
pub(crate) use jsonvalues::{format_g, truthy};
pub use mapper::{Mapper, MapperBase};

use crate::gojson::Value;

/// A JSON object, as Go's `map[string]any`.
pub type Map = crate::runner::Map;

/// `session.started`: `backend_session_id`, `model`.
pub const SESSION_STARTED: &str = "session.started";
/// `text.delta`: `text`.
pub const TEXT_DELTA: &str = "text.delta";
/// `reasoning.delta`: `text`.
pub const REASONING_DELTA: &str = "reasoning.delta";
/// `tool.started`: `id`, `name`, `input`.
pub const TOOL_STARTED: &str = "tool.started";
/// `tool.output`: `id`, `chunk`.
pub const TOOL_OUTPUT: &str = "tool.output";
/// `tool.finished`: `id`, `ok`.
pub const TOOL_FINISHED: &str = "tool.finished";
/// `permission.requested`: `request_id`, `tool`, `input`, `reason`.
pub const PERMISSION_REQUESTED: &str = "permission.requested";
/// `file.changed`: `path`, `kind`.
pub const FILE_CHANGED: &str = "file.changed";
/// `usage`: `input_tokens`, `output_tokens`, `cost_usd`.
pub const USAGE: &str = "usage";
/// `notice`: `message` (warnings that do not stop the turn).
pub const NOTICE: &str = "notice";
/// `error`: `message`, `kind`, `retryable`.
pub const ERROR: &str = "error";
/// `turn.completed`: `stop_reason` (`end_turn`, `error` or `cancelled`).
pub const TURN_COMPLETED: &str = "turn.completed";

/// The accepted permission modes (Go: `PermissionModes`).
pub const PERMISSION_MODES: [&str; 3] = ["read-only", "edit", "full"];

/// Go's `ValidPermission`.
#[must_use]
pub fn valid_permission(p: &str) -> bool {
    PERMISSION_MODES.contains(&p)
}

/// Go's `%v` of `PermissionModes`: `[read-only edit full]`.
fn permission_modes_text() -> String {
    format!("[{}]", PERMISSION_MODES.join(" "))
}

/// Builds an event's data from pairs.
pub(crate) fn data<const N: usize>(pairs: [(&str, Value); N]) -> Map {
    pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

/// A string value.
pub(crate) fn text(s: impl Into<String>) -> Value {
    Value::String(s.into())
}

/// One normalized player event (Go: `Event`). It serializes flat: `{"type": ..., <data>}`.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// The event type, such as [`TEXT_DELTA`].
    pub kind: String,
    /// Its data fields.
    pub data: Map,
}

impl Event {
    /// Go's `NewEvent`.
    #[must_use]
    pub fn new(kind: &str, data: Map) -> Self {
        Self {
            kind: kind.to_owned(),
            data,
        }
    }

    /// The flat form stored in transcripts and sent to the UI (Go: `ToMap`): the data
    /// with `"type"` set.
    #[must_use]
    pub fn to_map(&self) -> Map {
        let mut m = self.data.clone();
        m.insert("type".to_owned(), text(&self.kind));
        m
    }

    /// A string field, or `""` if absent or not a string (Go: `Str`).
    #[must_use]
    pub fn str(&self, key: &str) -> &str {
        jsonvalues::as_str(self.data.get(key))
    }
}

/// Go's `ClassifyError`: every message is `("other", false)` for now (an open owner
/// decision kept from Python).
#[must_use]
pub fn classify_error(_message: &str) -> (&'static str, bool) {
    ("other", false)
}

/// Go's `ErrorEvent`: an error event with its classification.
#[must_use]
pub fn error_event(message: &str) -> Event {
    let (kind, retryable) = classify_error(message);
    Event::new(
        ERROR,
        data([
            ("message", text(message)),
            ("kind", text(kind)),
            ("retryable", Value::Bool(retryable)),
        ]),
    )
}

fn turn_completed(reason: &str) -> Event {
    Event::new(TURN_COMPLETED, data([("stop_reason", text(reason))]))
}

/// What constructs a player for one session (Go: `Options`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// The project folder.
    pub cwd: String,
    /// The model; empty means the backend's default.
    pub model: String,
    /// How much the agent thinks, such as `high`; empty means the backend's default.
    pub effort: String,
    /// The user went back from another model to the backend's default. A resumed
    /// conversation keeps its last model when none is named, so it has to be told.
    pub model_reset: bool,
    /// The same for the effort.
    pub effort_reset: bool,
    /// One of [`PERMISSION_MODES`]; empty means `edit`.
    pub permission: String,
    /// The backend session to resume; empty starts a new one.
    pub session_id: String,
}

/// A picture attached to a prompt: a file Orchestra stored outside the project,
/// already checked to be a PNG, JPEG, GIF or WebP image (Go: `Image`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// The absolute path of the stored file.
    pub path: String,
    /// `image/png`, `image/jpeg`, `image/gif` or `image/webp`.
    pub media_type: String,
}

/// What a turn reports through `emit`.
pub type Emit<'a> = &'a mut dyn FnMut(Event);

/// One agent backend for one session (Go: `Player`).
///
/// [`Player::send`] runs one turn, calling `emit` for every event in order, and returns
/// when the turn has ended. It always emits exactly one [`TURN_COMPLETED`] (even on
/// failure) unless `ctx` is cancelled, in which case it stops the backend (killing any
/// process tree) and returns [`SendError::Cancelled`]. `emit` is called from the
/// thread that runs `send` only.
pub trait Player: Send + Sync {
    /// The registry id (`codex`, `claude`, `antigravity`).
    fn id(&self) -> &str;
    /// The backend session to resume next turn.
    fn session_id(&self) -> String;
    /// Runs one turn.
    ///
    /// # Errors
    ///
    /// [`SendError::Cancelled`] once `ctx` was cancelled.
    fn send(&self, ctx: &Context, prompt: &str, emit: Emit<'_>) -> Result<(), SendError>;
    /// Resolves a pending [`PERMISSION_REQUESTED`]. It may be called from any thread,
    /// also from inside `emit`.
    ///
    /// # Errors
    ///
    /// [`PermissionError`] when the request isn't pending or the answer can't be sent.
    fn answer_permission(&self, request_id: &str, allow: bool) -> Result<(), PermissionError>;
    /// Reports, after `send` has returned, whether everything the player started is
    /// confirmed stopped (Go: `Cleanup`). The first failure is kept: do not use the
    /// player again. A player that starts no processes returns `Ok`.
    ///
    /// # Errors
    ///
    /// [`CleanupError`] when something may still be running.
    fn cleanup(&self) -> Result<(), CleanupError>;
    /// The player as an [`ImageSender`], when it is one (Go: `player.(ImageSender)`).
    fn image_sender(&self) -> Option<&dyn ImageSender> {
        None
    }
    /// The player as a [`Snapshotter`], when it is one (Go: `player.(Snapshotter)`).
    fn snapshotter(&self) -> Option<&dyn Snapshotter> {
        None
    }
}

/// Players whose agent can look at images (Go: `ImageSender`). A turn with images is
/// only started on a player that has it and returns true from `accepts_images`.
pub trait ImageSender: Send + Sync {
    /// Whether this agent takes images.
    fn accepts_images(&self) -> bool;
    /// Runs one turn whose prompt carries images.
    ///
    /// # Errors
    ///
    /// As [`Player::send`].
    fn send_with_images(
        &self,
        ctx: &Context,
        prompt: &str,
        images: &[Image],
        emit: Emit<'_>,
    ) -> Result<(), SendError>;
}

/// Players whose conversation lives in Orchestra (OpenRouter), so the server can save
/// and restore it across restarts (Go: `Snapshotter`).
pub trait Snapshotter: Send + Sync {
    /// The conversation to save.
    fn snapshot_state(&self) -> Map;
    /// Changes whenever the state does.
    fn snapshot_revision(&self) -> i64;
    /// Puts a saved conversation back.
    ///
    /// # Errors
    ///
    /// Why the state can't be used, in Go's words.
    fn restore_state(&self, state: Map) -> Result<(), String>;
}

/// Answering a permission request failed (Go: `AnswerPermission`'s errors).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PermissionError {
    /// CLI players can't pause for approvals.
    Unsupported,
    /// No such request is waiting.
    NotPending,
    /// The answer couldn't be written, in Go's words.
    Write(String),
}

impl fmt::Display for PermissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => {
                f.write_str("this CLI backend does not support live permission requests")
            }
            Self::NotPending => f.write_str("permission request is not pending"),
            Self::Write(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for PermissionError {}

/// A player couldn't be constructed (Go: the errors of `NewCLIPlayer` and friends).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NewPlayerError {
    /// The permission isn't one of [`PERMISSION_MODES`].
    Permission,
    /// The saved session id would not be safe on a command line.
    SessionId(String),
    /// The folder couldn't be made absolute, in Go's words.
    Folder(String),
    /// The registry has no player with this id (Go: `registry.Get`).
    Unknown(String),
    /// Another reason, in Go's words (OpenRouter's checks).
    Other(String),
}

impl fmt::Display for NewPlayerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Permission => write!(f, "permission must be one of {}", permission_modes_text()),
            Self::SessionId(id) => write!(
                f,
                "refusing to resume: saved session id {} is not a plain id",
                orchestra_platform::go_quote(id)
            ),
            Self::Folder(reason) | Self::Unknown(reason) | Self::Other(reason) => {
                f.write_str(reason)
            }
        }
    }
}

impl std::error::Error for NewPlayerError {}

/// Go's `ValidSessionID`: `^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$`, the backend session ids
/// that are safe to put in argv (an id starting with `-` would be read as an option).
#[must_use]
pub fn valid_session_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    match bytes.split_first() {
        Some((first, rest)) => {
            first.is_ascii_alphanumeric()
                && rest.len() <= 127
                && rest
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(b))
        }
        None => false,
    }
}

/// Checks the options every player shares and makes the folder absolute (Go: the start
/// of `NewCLIPlayer` and `NewCodexApp`).
fn check_options(mut opts: Options) -> Result<Options, NewPlayerError> {
    if opts.permission.is_empty() {
        "edit".clone_into(&mut opts.permission);
    }
    if !valid_permission(&opts.permission) {
        return Err(NewPlayerError::Permission);
    }
    if !opts.session_id.is_empty() && !valid_session_id(&opts.session_id) {
        return Err(NewPlayerError::SessionId(opts.session_id));
    }
    opts.cwd = crate::core::config::go_abs(&opts.cwd)
        .map_err(|err| NewPlayerError::Folder(err.to_string()))?;
    Ok(opts)
}

/// Go's `permissionOrEdit`.
fn permission_or_edit(p: &str) -> &str {
    if p.is_empty() { "edit" } else { p }
}

#[cfg(test)]
#[path = "players/players_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[path = "players/mappers_tests.rs"]
pub(crate) mod mappers_tests;
