//! Projects and sessions, copied from Go's `Store.Projects`, `Project`, `AddProject`,
//! `knownPlayer`, `CreateSession`, `CreateSessionIn` and `Sessions`
//! (`internal/app/store.go`).

use std::fs;

use rusqlite::{OptionalExtension, params};

use super::folder::{normcase, project_name, resolve_strict};
use super::{
    DEFAULT_PLAYERS, PERMISSION_MODES, SESSION_COLUMNS, Session, Store, StoreError, now,
    scan_session,
};
use crate::core::model::random_hex;
use crate::gojson::Value;

/// One row of the projects table (Go's `Project`).
#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    /// The project id.
    pub id: String,
    /// The folder, as `normcase` writes it.
    pub path: String,
    /// The folder's name.
    pub name: String,
    /// When it was last opened, in Unix seconds.
    pub last_opened: f64,
}

/// A folder checked for `AddProject`: the part of Go's `AddProject` before its `s.tx`
/// (the value's type, `resolveStrict`, the folder check, the name). It touches the
/// file system, which can hang on a network share, so the app does it without the
/// store's lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProjectFolder {
    /// The resolved folder, as `normcase` writes it.
    normalized: String,
    /// Its name.
    name: String,
}

impl ProjectFolder {
    /// Checks the JSON value sent as a project path, with Go's messages.
    ///
    /// # Errors
    ///
    /// [`StoreError::Request`] for a value that isn't a folder path, a folder that
    /// doesn't exist (or whose resolved path isn't valid Unicode), or a file.
    pub(crate) fn check(path: &Value) -> Result<Self, StoreError> {
        let Value::String(text) = path else {
            return Err(StoreError::Request(PATH_NEEDED));
        };
        if py_strip(text).is_empty() {
            return Err(StoreError::Request(PATH_NEEDED));
        }
        let folder = resolve_strict(text).map_err(|_| StoreError::Request(NO_FOLDER))?;
        let info = fs::metadata(&folder).map_err(|_| StoreError::Request(NO_FOLDER))?;
        if !info.is_dir() {
            return Err(StoreError::Request(NOT_A_FOLDER));
        }
        Ok(Self {
            normalized: normcase(&folder),
            name: project_name(&folder),
        })
    }
}

/// Go's messages, word for word.
const PATH_NEEDED: &str = "path must be a non-empty folder path";
const NO_FOLDER: &str = "Project folder does not exist";
const NOT_A_FOLDER: &str = "Project path must be a folder";
const UNKNOWN_PROJECT: &str = "Unknown project";
const UNKNOWN_PLAYER: &str = "Unknown player";
const UNKNOWN_MODE: &str = "Unknown permission mode";
const BAD_MODEL: &str = "model must be a non-empty string or null";
const MODEL_NEEDED: &str = "OpenRouter requires a model";
const BAD_TITLE: &str = "title must contain 1 to 200 characters";

/// The longest model and title, in characters (Python's `len`).
const MAX_MODEL: usize = 256;
const MAX_TITLE: usize = 200;

fn scan_project(r: &rusqlite::Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: r.get(0)?,
        path: r.get(1)?,
        name: r.get(2)?,
        last_opened: r.get(3)?,
    })
}

/// Go's `isPySpace`: Python's `str.isspace` for what `str.strip` removes.
fn is_py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Go's `pyStrip` (Python's `str.strip()`).
pub(crate) fn py_strip(s: &str) -> &str {
    s.trim_matches(is_py_space)
}

/// Go's `pyLen` (Python's `len(str)`): the number of characters.
pub(crate) fn py_len(s: &str) -> usize {
    s.chars().count()
}

impl Store {
    /// Every project, most recently opened first (Go's `Projects`).
    ///
    /// # Errors
    ///
    /// [`StoreError::Sql`].
    pub fn projects(&self) -> Result<Vec<Project>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id,path,name,last_opened FROM projects ORDER BY last_opened DESC")?;
        let rows = stmt.query_map([], scan_project)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// One project, or [`StoreError::NotFound`] ("Unknown project").
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] or [`StoreError::Sql`].
    pub fn project(&self, pid: &str) -> Result<Project, StoreError> {
        self.conn
            .query_row(
                "SELECT id,path,name,last_opened FROM projects WHERE id=?",
                [pid],
                scan_project,
            )
            .optional()?
            .ok_or(StoreError::NotFound(UNKNOWN_PROJECT))
    }

    /// Registers an existing folder, or refreshes its `last_opened` (Go's `AddProject`).
    /// `path` is the JSON value sent, so its type is checked here with Go's messages.
    ///
    /// # Errors
    ///
    /// [`StoreError::Request`] for a value that isn't a folder path, a folder that
    /// doesn't exist or a file, or [`StoreError::Sql`].
    pub fn add_project(&mut self, path: &Value) -> Result<Project, StoreError> {
        let folder = ProjectFolder::check(path)?;
        self.insert_project(&folder)
    }

    /// The database part of Go's `AddProject` (its `s.tx`), for a folder already
    /// checked with [`ProjectFolder::check`].
    ///
    /// # Errors
    ///
    /// [`StoreError::Sql`].
    pub(crate) fn insert_project(&mut self, folder: &ProjectFolder) -> Result<Project, StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO projects VALUES (?,?,?,?)
\t\t\tON CONFLICT(path) DO UPDATE SET last_opened=excluded.last_opened",
            params![random_hex(16), folder.normalized, folder.name, now()],
        )?;
        let project = tx.query_row(
            "SELECT id,path,name,last_opened FROM projects WHERE path=?",
            [&folder.normalized],
            scan_project,
        )?;
        tx.commit()?;
        Ok(project)
    }

    /// Go's `knownPlayer`: the app's store always knows Go's `DefaultPlayers`.
    fn known_player(id: &str) -> bool {
        DEFAULT_PLAYERS.contains(&id)
    }

    /// Validates and inserts a new idle session (Go's `CreateSession`). The values are
    /// the JSON values sent ([`Value::Null`] for none), checked here with Go's messages;
    /// a null title means "New session".
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown project, [`StoreError::Request`] for an
    /// invalid value, or [`StoreError::Sql`].
    pub fn create_session(
        &mut self,
        pid: &str,
        new: &NewSession<'_>,
        base_commit: Option<&str>,
    ) -> Result<Session, StoreError> {
        self.create_session_in(pid, new, base_commit, None)
    }

    /// [`Store::create_session`] for a session that works in `worktree`, an isolated
    /// session's own git worktree, instead of the project folder (Go's
    /// `CreateSessionIn`); `None` means the project.
    ///
    /// # Errors
    ///
    /// As [`Store::create_session`].
    pub fn create_session_in(
        &mut self,
        pid: &str,
        new: &NewSession<'_>,
        base_commit: Option<&str>,
        worktree: Option<&str>,
    ) -> Result<Session, StoreError> {
        self.project(pid)?;
        let player = match new.player {
            Value::String(player) if Self::known_player(player) => player,
            _ => return Err(StoreError::Request(UNKNOWN_PLAYER)),
        };
        let permission = match new.permission {
            Value::String(mode) if PERMISSION_MODES.contains(&mode.as_str()) => mode,
            _ => return Err(StoreError::Request(UNKNOWN_MODE)),
        };
        let model = match new.model {
            Value::Null => None,
            Value::String(m) if !py_strip(m).is_empty() && py_len(m) <= MAX_MODEL => Some(m),
            _ => return Err(StoreError::Request(BAD_MODEL)),
        };
        if player == "openrouter" && model.is_none() {
            return Err(StoreError::Request(MODEL_NEEDED));
        }
        let title = match new.title {
            Value::Null => "New session",
            Value::String(t) if !py_strip(t).is_empty() && py_len(t) <= MAX_TITLE => t,
            _ => return Err(StoreError::Request(BAD_TITLE)),
        };
        let (sid, created) = (random_hex(16), now());
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO sessions VALUES (?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                sid,
                pid,
                player,
                model,
                title,
                worktree,
                None::<String>,
                "idle",
                created,
                created,
                permission,
                base_commit
            ],
        )?;
        tx.commit()?;
        self.session(&sid)
    }

    /// A project's sessions, most recently updated first (Go's `Sessions`).
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown project, or [`StoreError::Sql`].
    pub fn sessions(&self, pid: &str) -> Result<Vec<Session>, StoreError> {
        self.project(pid)?;
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SESSION_COLUMNS} FROM sessions WHERE project_id=? ORDER BY updated DESC"
        ))?;
        let rows = stmt.query_map([pid], scan_session)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}

/// What a new session is made from: the JSON values sent, [`Value::Null`] for none
/// (Go passes them as `any`).
#[derive(Debug, Clone, Copy)]
pub struct NewSession<'a> {
    /// The player id.
    pub player: &'a Value,
    /// The model, or null.
    pub model: &'a Value,
    /// The permission mode.
    pub permission: &'a Value,
    /// The title, or null for "New session".
    pub title: &'a Value,
}

#[cfg(test)]
#[path = "projects_tests.rs"]
pub(crate) mod tests;
