//! What a user chose for a session: model, effort, access and title. They can be changed
//! while the session goes on ([`Store::change_session`]).
//!
//! The effort, and whether the model or the effort was ever changed, are in a table of
//! their own instead of new columns of `sessions`: Orchestra 0.1.0 inserts sessions without
//! naming the columns, so with one more column it could no longer make a session in a folder
//! that this version has opened.

use std::collections::BTreeMap;

use rusqlite::params;

use super::projects::{py_len, py_strip};
use super::remove::{check_archived, set_archived};
use super::{PERMISSION_MODES, Record, Session, Store, StoreError};
use crate::gojson::Value;

/// The table behind [`Session::effort`]. A session without a row has no effort and was never
/// changed.
pub(super) const CHOICES_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS session_choices (
    session_id TEXT PRIMARY KEY REFERENCES sessions(id), effort TEXT,
    model_changed INTEGER NOT NULL DEFAULT 0, effort_changed INTEGER NOT NULL DEFAULT 0);
";

/// The journal event of [`Store::change_session`]. It has only the keys that changed.
pub const SESSION_CHANGED: &str = "session.changed";

const UNKNOWN_MODE: &str = "Unknown permission mode";
const BAD_MODEL: &str = "model must be a non-empty string or null";
const MODEL_NEEDED: &str = "OpenRouter requires a model";
const NEW_TITLE: &str = "title must contain 1 to 200 characters and no control characters";
const BAD_EFFORT: &str = "effort must be null or one that this agent knows, such as low or high";
const NO_EFFORT: &str = "OpenRouter has no effort to choose";

/// The longest model and title, in characters.
const MAX_MODEL: usize = 256;
pub(super) const MAX_TITLE: usize = 200;

/// The efforts an agent's program takes, from the least to the most; none for one that
/// has no such choice.
#[must_use]
pub fn efforts_of(player: &str) -> &'static [&'static str] {
    match player {
        "codex" => &[
            "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
        ],
        "claude" | "antigravity" => &["low", "medium", "high", "xhigh", "max"],
        _ => &[],
    }
}

/// Whether a model's id can be saved and passed to an agent's program: not empty, not too
/// long, without control characters, and not read as an option. Any other id is allowed, as
/// the agent's list may be old or missing.
pub(crate) fn valid_model(id: &str) -> bool {
    !py_strip(id).is_empty()
        && py_len(id) <= MAX_MODEL
        && !id.starts_with('-')
        && !id.chars().any(char::is_control)
}

/// The model for a session of `player`, from the JSON value sent.
pub(super) fn check_model<'a>(
    player: &str,
    value: &'a Value,
) -> Result<Option<&'a str>, StoreError> {
    match value {
        Value::Null if player == "openrouter" => Err(StoreError::Request(MODEL_NEEDED)),
        Value::Null => Ok(None),
        Value::String(id) if valid_model(id) => Ok(Some(id)),
        _ => Err(StoreError::Request(BAD_MODEL)),
    }
}

/// The effort for a session of `player`, from the JSON value sent.
pub(crate) fn check_effort<'a>(
    player: &str,
    value: &'a Value,
) -> Result<Option<&'a str>, StoreError> {
    match value {
        Value::Null => Ok(None),
        Value::String(effort) if efforts_of(player).contains(&effort.as_str()) => Ok(Some(effort)),
        _ if player == "openrouter" => Err(StoreError::Request(NO_EFFORT)),
        _ => Err(StoreError::Request(BAD_EFFORT)),
    }
}

/// The permission mode, from the JSON value sent.
pub(super) fn check_permission(value: &Value) -> Result<&str, StoreError> {
    match value {
        Value::String(mode) if PERMISSION_MODES.contains(&mode.as_str()) => Ok(mode),
        _ => Err(StoreError::Request(UNKNOWN_MODE)),
    }
}

/// A title to replace the old one, without the spaces around it.
fn check_new_title(value: &Value) -> Result<&str, StoreError> {
    match value {
        Value::String(title)
            if !py_strip(title).is_empty()
                && py_len(title) <= MAX_TITLE
                && !title.chars().any(char::is_control) =>
        {
            Ok(py_strip(title))
        }
        _ => Err(StoreError::Request(NEW_TITLE)),
    }
}

/// What to change in a session; `None` leaves a value as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionChange {
    /// The model, or none for the agent's own.
    model: Option<Option<String>>,
    /// The effort, or none for the agent's own.
    effort: Option<Option<String>>,
    permission: Option<String>,
    title: Option<String>,
    archived: Option<bool>,
}

impl SessionChange {
    /// The keys of the JSON object that [`SessionChange::parse`] reads.
    pub const KEYS: [&'static str; 5] = ["model", "effort", "permission", "title", "archived"];

    /// Checks the JSON values sent for a session of `player`.
    ///
    /// # Errors
    ///
    /// [`StoreError::Request`] for an invalid value or for an object without any of the
    /// [`SessionChange::KEYS`].
    pub fn parse(player: &str, sent: &BTreeMap<String, Value>) -> Result<Self, StoreError> {
        let owned = |text: Option<&str>| text.map(str::to_owned);
        let change = Self {
            model: match sent.get("model") {
                Some(value) => Some(owned(check_model(player, value)?)),
                None => None,
            },
            effort: match sent.get("effort") {
                Some(value) => Some(owned(check_effort(player, value)?)),
                None => None,
            },
            permission: match sent.get("permission") {
                Some(value) => Some(check_permission(value)?.to_owned()),
                None => None,
            },
            title: match sent.get("title") {
                Some(value) => Some(check_new_title(value)?.to_owned()),
                None => None,
            },
            archived: match sent.get("archived") {
                Some(value) => Some(check_archived(value)?),
                None => None,
            },
        };
        if change == Self::default() {
            return Err(StoreError::Request(
                "Send at least one of model, effort, permission, title and archived",
            ));
        }
        Ok(change)
    }

    /// Without what `session` has already.
    #[must_use]
    pub fn against(mut self, session: &Session) -> Self {
        self.model = self.model.filter(|model| *model != session.model);
        self.effort = self.effort.filter(|effort| *effort != session.effort);
        self.permission = self.permission.filter(|mode| *mode != session.permission);
        self.title = self.title.filter(|title| *title != session.title);
        self.archived = self.archived.filter(|on| *on != session.archived);
        self
    }

    /// Whether nothing would change.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Whether the session would leave the list.
    #[must_use]
    pub fn archives(&self) -> bool {
        self.archived == Some(true)
    }

    /// Whether more than the title would change: that needs a session without a turn.
    #[must_use]
    pub fn is_for_next_turn(&self) -> bool {
        self.model.is_some() || self.effort.is_some() || self.permission.is_some()
    }

    /// The journal event: only the keys that change, with their new values.
    fn event(&self) -> BTreeMap<String, Value> {
        let text = |text: &String| Value::String(text.clone());
        let nullable = |choice: &Option<String>| choice.as_ref().map_or(Value::Null, text);
        [
            ("model", self.model.as_ref().map(nullable)),
            ("effort", self.effort.as_ref().map(nullable)),
            ("permission", self.permission.as_ref().map(text)),
            ("title", self.title.as_ref().map(text)),
            ("archived", self.archived.map(Value::Bool)),
            ("type", Some(Value::String(SESSION_CHANGED.to_owned()))),
        ]
        .into_iter()
        .filter_map(|(key, value)| Some((key.to_owned(), value?)))
        .collect()
    }
}

impl Store {
    /// Changes a session and journals [`SESSION_CHANGED`] in one transaction, so that a
    /// reader of the journal always sees from where on another model answered or the agent
    /// had other access. `None`: the session has all of it already, and nothing was written.
    ///
    /// `updated`, by which sessions are sorted, stays: nothing happened in the session.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown session, or [`StoreError::Sql`].
    pub fn change_session(
        &mut self,
        sid: &str,
        change: &SessionChange,
    ) -> Result<Option<Record>, StoreError> {
        let session = self.session(sid)?;
        let change = change.clone().against(&session);
        if change.is_empty() {
            return Ok(None);
        }
        let record = self.journal(sid, &change.event(), |tx| {
            tx.execute(
                "UPDATE sessions SET model=?,permission=?,title=? WHERE id=?",
                params![
                    change.model.as_ref().unwrap_or(&session.model),
                    change.permission.as_ref().unwrap_or(&session.permission),
                    change.title.as_ref().unwrap_or(&session.title),
                    sid
                ],
            )?;
            if let Some(archived) = change.archived {
                set_archived(tx, sid, archived)?;
            }
            if change.model.is_none() && change.effort.is_none() {
                return Ok(());
            }
            tx.execute(
                "INSERT INTO session_choices VALUES (?,?,?,?)
                 ON CONFLICT(session_id) DO UPDATE SET effort=excluded.effort,
                    model_changed=excluded.model_changed,effort_changed=excluded.effort_changed",
                params![
                    sid,
                    change.effort.as_ref().unwrap_or(&session.effort),
                    session.model_changed || change.model.is_some(),
                    session.effort_changed || change.effort.is_some()
                ],
            )?;
            Ok(())
        })?;
        Ok(Some(record))
    }
}

#[cfg(test)]
#[path = "choices_tests.rs"]
mod tests;
