//! The app's SQLite journal, copied from Go's `internal/app/store.go` and
//! `store_runs.go` (Go reference: see `CHECKPOINT.md`).
//!
//! So far: opening a data folder (server lock, recovery, transcript repair), adding an
//! event, the `cleanup_pending` records that keep a project blocked until cleanup is
//! confirmed, settings, and (PR 3C-1) projects, session creation and listing, search
//! (`search.go`) and attachments (`attachments.go`). Rust and Go must be able to open the same folder one after the other, so
//! every statement, PRAGMA and payload byte matches Go's.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use orchestra_platform::go_quote;
use orchestra_platform::lock::{ServerLock, ServerLockError};
use orchestra_platform::nofollow::open_append_no_follow;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

use crate::gojson::{self, UnsupportedNumber, Value};

mod attachments;
mod choices;
mod folder;
mod projects;
mod remove;
mod runs;
mod search;
mod settings;
pub use attachments::Attachment;
pub(crate) use attachments::{MAX_IMAGE_BYTES, is_plain_dir};
pub use choices::{SESSION_CHANGED, SessionChange, efforts_of};
pub(crate) use choices::{check_effort, valid_model};
#[cfg(test)]
pub(crate) use folder::slow_resolve;
pub(crate) use folder::{normcase, resolve_strict};
pub(crate) use projects::ProjectFolder;
pub(crate) use projects::py_strip;
pub use projects::{NewSession, Project};
pub use runs::{
    RUN_CANCELLED, RUN_DONE, RUN_FAILED, RUN_INTERRUPTED, RUN_KEEPING, RUN_KEPT, RUN_RUNNING, Run,
    RunMember, RunRound, RunState, VerifyOutcome,
};
pub use search::{CancelOnDrop, SearchHit, SearchResult, SearchStop};
#[cfg(test)]
pub(crate) use search::{SEARCH_TIMEOUT, matching_started};
pub(crate) use search::{check_query, fold_key, is_bidi_control, search_in};
pub use settings::{DEFAULT_PLAYERS, PERMISSION_MODES, Settings};

/// The database file in the data folder.
pub const DATABASE_FILE: &str = "orchestra.db";

/// Go's `schema`, byte for byte: SQLite stores this text in `sqlite_master`.
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY, path TEXT UNIQUE NOT NULL, name TEXT NOT NULL, last_opened REAL NOT NULL);
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id),
    player TEXT NOT NULL, model TEXT, title TEXT NOT NULL, worktree TEXT,
    backend_session_id TEXT, status TEXT NOT NULL, created REAL NOT NULL,
    updated REAL NOT NULL, permission TEXT NOT NULL, base_commit TEXT);
CREATE TABLE IF NOT EXISTS events (
    session_id TEXT NOT NULL REFERENCES sessions(id), seq INTEGER NOT NULL,
    payload TEXT NOT NULL, PRIMARY KEY(session_id,seq));
CREATE TABLE IF NOT EXISTS player_states (
    session_id TEXT PRIMARY KEY REFERENCES sessions(id), payload TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS cleanup_pending (
    session_id TEXT PRIMARY KEY REFERENCES sessions(id));
";

/// Go's `runsSchema`, byte for byte.
const RUNS_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS runs (
    id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id),
    kind TEXT NOT NULL, status TEXT NOT NULL, state TEXT NOT NULL,
    created REAL NOT NULL, updated REAL NOT NULL);
";

/// What Go runs on its one connection when it opens the store, in order.
const OPEN_STATEMENTS: [&str; 7] = [
    "PRAGMA busy_timeout=5000",
    "PRAGMA foreign_keys=ON",
    "PRAGMA journal_mode=WAL",
    SCHEMA,
    RUNS_SCHEMA,
    choices::CHOICES_SCHEMA,
    remove::REMOVE_SCHEMA,
];

/// The highest `PRAGMA user_version` this program can work with. A later version raises it
/// only for a change that this one could not live with; a new table is none.
const KNOWN_VERSION: i64 = 0;

/// What [`scan_session`] reads, from [`SESSION_TABLES`].
const SESSION_COLUMNS: &str = "sessions.id,sessions.project_id,sessions.player,sessions.model,sessions.title,sessions.worktree,sessions.backend_session_id,sessions.status,sessions.created,sessions.updated,sessions.permission,sessions.base_commit,choices.effort,COALESCE(choices.model_changed,0),COALESCE(choices.effort_changed,0),archived.session_id IS NOT NULL";
const SESSION_COLUMN_COUNT: usize = 16;
const SESSION_TABLES: &str = "sessions LEFT JOIN session_choices AS choices ON choices.session_id=sessions.id LEFT JOIN archived_sessions AS archived ON archived.session_id=sessions.id";

/// Go's `blockedSQL`: sessions whose processes may still be running.
const BLOCKED_SQL: &str = "(sessions.status IN ('cleanup_failed','interrupted')
\tOR EXISTS(SELECT 1 FROM cleanup_pending WHERE session_id=sessions.id))";

/// Event types that change a session (Go: `players.SessionStarted`, `TurnCompleted`).
const SESSION_STARTED: &str = "session.started";
const TURN_COMPLETED: &str = "turn.completed";
const MESSAGE_USER: &str = "message.user";

/// Go's `statusMerged` and `statusDiscarded`: a closed session stays closed.
fn closed_status(status: &str) -> bool {
    status == "merged" || status == "discarded"
}

/// Go's `terminalStatus`: a turn's stop reason gives the session's status.
fn terminal_status(stop_reason: &str) -> &'static str {
    match stop_reason {
        "end_turn" => "idle",
        "cancelled" => "cancelled",
        "interrupted" => "interrupted",
        _ => "error",
    }
}

/// The current time as float Unix seconds, as Go's `model.Now` computes it.
fn now() -> f64 {
    let nanos = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_nanos()).unwrap_or(i64::MAX),
        Err(before) => i64::try_from(before.duration().as_nanos()).map_or(i64::MIN, |n| -n),
    };
    // The same two steps as Go: float64(UnixNano()) / 1e9.
    nanos as f64 / 1e9
}

/// One row of the sessions table. Nullable columns are `Option`s.
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    /// The session id.
    pub id: String,
    /// The project it belongs to.
    pub project_id: String,
    /// The player (agent) id.
    pub player: String,
    /// The model, if one was chosen.
    pub model: Option<String>,
    /// The title.
    pub title: String,
    /// An isolated session's own worktree.
    pub worktree: Option<String>,
    /// The agent's own session id.
    pub backend_session_id: Option<String>,
    /// The status, such as `idle`, `running` or `cleanup_failed`.
    pub status: String,
    /// When it was created, in Unix seconds.
    pub created: f64,
    /// When it last changed, in Unix seconds.
    pub updated: f64,
    /// The permission mode.
    pub permission: String,
    /// The commit an isolated session started from.
    pub base_commit: Option<String>,
    /// How much the agent thinks, if that was chosen.
    pub effort: Option<String>,
    /// The model was changed after the session was made. A conversation keeps the model it
    /// had last, so none then means that the agent has to go back to its own.
    pub model_changed: bool,
    /// The same for the effort.
    pub effort_changed: bool,
    /// It is out of the list, until it gets a message or the user takes it back.
    pub archived: bool,
}

/// A session whose project needs recovery, with its project's folder.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockedSession {
    /// The session.
    pub session: Session,
    /// The project's folder.
    pub path: String,
}

/// One journal event: the stored JSON payload and its sequence number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// The event's number in its session, from 1.
    pub seq: i64,
    /// The event's `"type"`, or `""`.
    pub kind: String,
    /// The stored JSON text.
    pub payload: String,
}

/// Why a store operation failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum StoreError {
    /// Another server holds the data folder (Go's `ErrServerOwned`).
    Owned,
    /// `server.lock` couldn't be opened.
    Lock(ServerLockError),
    /// A file or folder operation failed.
    Io {
        /// What was done, as Go names it: `mkdir`, `chmod`, `open`, `write`, `rename`.
        op: &'static str,
        /// The file or folder.
        path: PathBuf,
        /// The operating system's error.
        source: io::Error,
    },
    /// A newer version of Orchestra changed the data so that this one can't use it.
    Newer(i64),
    /// SQLite failed.
    Sql(rusqlite::Error),
    /// A value can't be written as JSON.
    Encode(UnsupportedNumber),
    /// Something asked for doesn't exist (Go's `NotFoundError`), such as
    /// "Unknown session".
    NotFound(&'static str),
    /// The request is invalid (Go's `RequestError`).
    Request(&'static str),
    /// Saved data can't be read, such as a player snapshot that isn't a JSON object.
    /// Go returns its JSON error, which the server shows as an internal error.
    Corrupt(String),
    /// A search was cancelled or ran out of time in the middle of reading a session
    /// (Go's context error, an internal error).
    Cancelled(&'static str),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // Go's ErrServerOwned, word for word.
            Self::Owned => f.write_str("Another Orchestra server owns this data directory."),
            Self::Lock(err) => err.fmt(f),
            Self::Io { op, path, source } => write!(f, "{op} {}: {source}", path.display()),
            Self::Newer(version) => write!(
                f,
                "This data folder was used by a newer version of Orchestra (data version {version}, this program knows {KNOWN_VERSION}). Update Orchestra, or name another folder with --data-dir."
            ),
            Self::Sql(err) => err.fmt(f),
            Self::Encode(err) => err.fmt(f),
            Self::NotFound(msg) | Self::Request(msg) => f.write_str(msg),
            Self::Corrupt(msg) => f.write_str(msg),
            Self::Cancelled(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Lock(err) => Some(err),
            Self::Io { source, .. } => Some(source),
            Self::Sql(err) => Some(err),
            Self::Encode(err) => Some(err),
            Self::Owned
            | Self::Newer(_)
            | Self::NotFound(_)
            | Self::Request(_)
            | Self::Corrupt(_)
            | Self::Cancelled(_) => None,
        }
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sql(err)
    }
}

impl From<UnsupportedNumber> for StoreError {
    fn from(err: UnsupportedNumber) -> Self {
        Self::Encode(err)
    }
}

/// How many warnings the store keeps until they are taken; older ones are dropped.
pub const MAX_WARNINGS: usize = 100;

fn io_error(op: &'static str, path: &Path) -> impl FnOnce(io::Error) -> StoreError {
    let path = path.to_path_buf();
    move |source| StoreError::Io { op, path, source }
}

/// The SQLite journal with player snapshots and repairable JSONL transcripts. One server
/// process owns a data folder at a time.
///
/// The fields are dropped in order: the database closes before the server lock is
/// released, as in Go's `Close`.
#[derive(Debug)]
pub struct Store {
    conn: Connection,
    _lock: ServerLock,
    /// The data folder (Go's `s.root`).
    root: PathBuf,
    transcripts: PathBuf,
    warnings: Vec<String>,
    /// The sessions whose transcript mirror was compared with the journal since the start.
    checked: HashSet<String>,
}

impl Store {
    /// Opens (creating if needed) the data folder `root`, takes its `server.lock`, marks
    /// turns and runs interrupted by an abrupt stop, and repairs the transcript mirrors of
    /// those sessions: Go's `OpenStore`, which repaired all. The others are repaired when they
    /// are used ([`Store::check_mirror`]). Unlike Go, an empty `root` is not replaced by `~/.orchestra`;
    /// the caller passes the folder.
    ///
    /// # Errors
    ///
    /// [`StoreError::Owned`] if another server holds the folder, and other errors if a
    /// folder, the lock file or the database can't be opened or recovered.
    pub fn open(root: &Path) -> Result<Self, StoreError> {
        create_private_dir_all(root).map_err(io_error("mkdir", root))?;
        // Transcripts hold file contents and command output: keep an existing folder
        // private too (no effect on Windows ACLs).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(root, fs::Permissions::from_mode(0o700))
                .map_err(io_error("chmod", root))?;
        }
        let transcripts = root.join("sessions");
        match create_private_dir(&transcripts) {
            Err(err) if err.kind() != io::ErrorKind::AlreadyExists => {
                return Err(io_error("mkdir", &transcripts)(err));
            }
            _ => {}
        }
        let lock = ServerLock::take(root).map_err(|err| match err {
            ServerLockError::Owned => StoreError::Owned,
            other => StoreError::Lock(other),
        })?;
        let conn = open_database(&root.join(DATABASE_FILE))?;
        let mut store = Self {
            conn,
            _lock: lock,
            root: root.to_path_buf(),
            transcripts,
            warnings: Vec::new(),
            checked: HashSet::new(),
        };
        store.recover()?;
        Ok(store)
    }

    /// Closes the database, then releases the server lock. The lock file itself remains.
    ///
    /// # Errors
    ///
    /// [`StoreError::Sql`] if SQLite can't close the database. The lock is released
    /// either way.
    pub fn close(self) -> Result<(), StoreError> {
        let Self {
            conn, _lock: lock, ..
        } = self;
        let closed = conn.close().map_err(|(_, err)| StoreError::Sql(err));
        drop(lock);
        closed
    }

    /// The data folder (Go's `Root`).
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `sessions/<sid>.jsonl`. Code that writes it checks the id with
    /// [`plain_session_id`] first.
    pub fn transcript_path(&self, sid: &str) -> PathBuf {
        self.transcripts.join(format!("{sid}.jsonl"))
    }

    /// Messages that Go logs and goes on: a transcript mirror that couldn't be written.
    /// Only the newest [`MAX_WARNINGS`] are kept, so a caller that never takes them can't
    /// make the store grow without limit.
    pub fn take_warnings(&mut self) -> Vec<String> {
        std::mem::take(&mut self.warnings)
    }

    fn recover(&mut self) -> Result<(), StoreError> {
        self.interrupt_runs()?;
        let rows = {
            let mut stmt = self.conn.prepare(
                "SELECT id,status,
\t\t\tEXISTS(SELECT 1 FROM cleanup_pending WHERE session_id=sessions.id) FROM sessions",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for (id, status, cleanup_pending) in rows {
            match status.as_str() {
                "running" | "waiting_permission" | "cancelling" => {
                    let event = BTreeMap::from([
                        ("type".to_owned(), Value::String(TURN_COMPLETED.to_owned())),
                        (
                            "stop_reason".to_owned(),
                            Value::String("interrupted".to_owned()),
                        ),
                    ]);
                    self.append(&id, &event, None)?; // repairs its transcript, too
                }
                // Already shown as needing confirmation.
                "interrupted" | "cleanup_failed" => {}
                // The turn's last event was saved, but not that its cleanup was confirmed.
                // A merged or discarded session stays closed; its record still blocks the
                // folder.
                _ => {
                    if cleanup_pending && !closed_status(&status) {
                        self.update_session_status(&id, "cleanup_failed")?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Repairs the session's transcript mirror if it doesn't match the journal, once after
    /// each start: when the session is opened, and before its first new event. A failure is a
    /// warning, as the journal has everything.
    pub(crate) fn check_mirror(&mut self, sid: &str) {
        if !self.checked.insert(sid.to_owned()) {
            return;
        }
        if let Err(err) = self.repair(sid) {
            self.warn(format!(
                "orchestra app: transcript repair failed for session {sid}: {err}"
            ));
        }
    }

    /// One session, or [`StoreError::NotFound`] ("Unknown session").
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] or [`StoreError::Sql`].
    pub fn session(&self, sid: &str) -> Result<Session, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {SESSION_COLUMNS} FROM {SESSION_TABLES} WHERE sessions.id=?"),
                [sid],
                scan_session,
            )
            .optional()?
            .ok_or(StoreError::NotFound("Unknown session"))
    }

    /// Sets the status and `updated`: Go's `UpdateSession` with only `"status"`.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown session, or [`StoreError::Sql`].
    pub fn update_session_status(&mut self, sid: &str, status: &str) -> Result<(), StoreError> {
        self.session(sid)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE sessions SET status=?,updated=? WHERE id=?",
            params![status, now(), sid],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Sets the title and `updated`: Go's `UpdateSession` with only `"title"`.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown session, or [`StoreError::Sql`].
    pub fn update_session_title(&mut self, sid: &str, title: &str) -> Result<(), StoreError> {
        self.session(sid)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE sessions SET title=?,updated=? WHERE id=?",
            params![title, now(), sid],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Saves a turn's final status. `clean` means everything the turn started is
    /// confirmed stopped; only then, in the same transaction, is the session's
    /// `cleanup_pending` record removed. Like Go, it doesn't check that the session
    /// exists.
    ///
    /// # Errors
    ///
    /// [`StoreError::Sql`].
    pub fn end_turn(&mut self, sid: &str, status: &str, clean: bool) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE sessions SET status=?,updated=? WHERE id=?",
            params![status, now(), sid],
        )?;
        if clean {
            tx.execute("DELETE FROM cleanup_pending WHERE session_id=?", [sid])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Records, before something starts processes in a session's folder outside a turn,
    /// that their cleanup is pending. [`Store::end_turn`] removes it.
    ///
    /// # Errors
    ///
    /// [`StoreError::Sql`], also for an unknown session (its foreign key).
    pub fn begin_cleanup(&mut self, sid: &str) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute("INSERT OR IGNORE INTO cleanup_pending VALUES (?)", [sid])?;
        remove::bring_back_for(&tx, sid)?;
        tx.commit()?;
        Ok(())
    }

    /// Removes the record from [`Store::begin_cleanup`] once the cleanup was confirmed,
    /// without changing the session's status (Go: `EndCleanup`).
    ///
    /// # Errors
    ///
    /// [`StoreError::Sql`].
    pub fn end_cleanup(&mut self, sid: &str) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM cleanup_pending WHERE session_id=?", [sid])?;
        tx.commit()?;
        Ok(())
    }

    /// Marks every open session working in `worktree` as `status` (`merged` or
    /// `discarded`): the folder is gone, so none of them can run again (Go:
    /// `CloseSessionsIn`).
    ///
    /// # Errors
    ///
    /// [`StoreError::Sql`].
    pub fn close_sessions_in(&mut self, worktree: &str, status: &str) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE sessions SET status=?,updated=? WHERE worktree=? AND status NOT IN (?,?)",
            params![status, now(), worktree, "merged", "discarded"],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Whether the session is one of [`Store::blocked_sessions`].
    ///
    /// # Errors
    ///
    /// [`StoreError::Sql`].
    pub fn blocked(&self, sid: &str) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=? AND {BLOCKED_SQL})"),
            [sid],
            |r| r.get(0),
        )?)
    }

    /// Sessions whose processes may still be running, with their projects' folders:
    /// status `cleanup_failed` or `interrupted`, or cleanup not confirmed yet (which
    /// includes running turns). The order is SQLite's, as in Go.
    ///
    /// # Errors
    ///
    /// [`StoreError::Sql`].
    pub fn blocked_sessions(&self) -> Result<Vec<BlockedSession>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SESSION_COLUMNS}, projects.path FROM {SESSION_TABLES}
\t\t\tJOIN projects ON projects.id=sessions.project_id WHERE {BLOCKED_SQL}"
        ))?;
        let rows = stmt.query_map([], |r| {
            Ok(BlockedSession {
                session: scan_session(r)?,
                path: r.get(SESSION_COLUMN_COUNT)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Journals one event with the next seq, optionally with the player's state snapshot,
    /// in one transaction: Go's `Append`. A `session.started` event records the backend
    /// session id; `message.user` and `turn.completed` set the session's status with the
    /// event, and `message.user` also records that the turn's cleanup is pending. The
    /// JSONL mirror is written afterwards; if that fails, the store keeps a warning
    /// (Go logs it) and the mirror is repaired when the session is used after the next start.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown session, [`StoreError::Encode`] for a
    /// number JSON can't hold, or [`StoreError::Sql`].
    pub fn append(
        &mut self,
        sid: &str,
        event: &BTreeMap<String, Value>,
        state: Option<&BTreeMap<String, Value>>,
    ) -> Result<Record, StoreError> {
        self.session(sid)?;
        let kind = event_kind(event);
        let state_payload = match state {
            Some(state) => {
                let mut text = String::new();
                gojson::encode_object(state, &mut text)?;
                Some(text)
            }
            None => None,
        };
        self.journal(sid, event, |tx| {
            if let Some(state_payload) = state_payload {
                tx.execute(
                    "INSERT INTO player_states VALUES (?,?)
\t\t\t\tON CONFLICT(session_id) DO UPDATE SET payload=excluded.payload",
                    params![sid, state_payload],
                )?;
            }
            if kind == SESSION_STARTED
                && let Some(Value::String(id)) = event.get("backend_session_id")
                && !id.is_empty()
            {
                tx.execute(
                    "UPDATE sessions SET backend_session_id=? WHERE id=?",
                    params![id, sid],
                )?;
            }
            if kind == MESSAGE_USER {
                tx.execute("INSERT OR IGNORE INTO cleanup_pending VALUES (?)", [sid])?;
                remove::set_archived(tx, sid, false)?;
                remove::bring_back_for(tx, sid)?;
            }
            if kind == TURN_COMPLETED || kind == MESSAGE_USER {
                let status = if kind == TURN_COMPLETED {
                    match event.get("stop_reason") {
                        Some(Value::String(reason)) => terminal_status(reason),
                        _ => terminal_status(""),
                    }
                } else {
                    "running"
                };
                tx.execute(
                    "UPDATE sessions SET status=?,updated=? WHERE id=?",
                    params![status, now(), sid],
                )?;
            }
            Ok(())
        })
    }

    /// Saves one event with the next seq and, in the same transaction, what `also` changes;
    /// then writes the event to the JSONL mirror.
    fn journal(
        &mut self,
        sid: &str,
        event: &BTreeMap<String, Value>,
        also: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<(), StoreError>,
    ) -> Result<Record, StoreError> {
        if plain_session_id(sid) {
            self.check_mirror(sid); // else the new line would follow a gap
        }
        let tx = self.conn.transaction()?;
        let seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq),0)+1 FROM events WHERE session_id=?",
            [sid],
            |r| r.get(0),
        )?;
        let payload = encode_record(event, seq, now())?;
        tx.execute(
            "INSERT INTO events VALUES (?,?,?)",
            params![sid, seq, payload],
        )?;
        also(&tx)?;
        tx.commit()?;
        if !plain_session_id(sid) {
            self.warn("orchestra app: transcript mirror skipped for a session id that is not a plain name; durable journal retained".to_owned());
        } else if append_line(&self.transcript_path(sid), &payload).is_err() {
            self.warn(format!(
                "orchestra app: transcript mirror write failed; durable journal retained for session {sid}"
            ));
        }
        Ok(Record {
            seq,
            kind: event_kind(event).to_owned(),
            payload,
        })
    }

    /// Up to `limit` records with seq greater than `after`.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown session, [`StoreError::Request`] for an
    /// offset below 0 or a limit outside 1 to 1000, or [`StoreError::Sql`].
    pub fn events(&self, sid: &str, after: i64, limit: i64) -> Result<Vec<Record>, StoreError> {
        self.session(sid)?;
        if after < 0 || !(1..=1000).contains(&limit) {
            return Err(StoreError::Request("Invalid event offset or page size"));
        }
        let mut stmt = self.conn.prepare(
            "SELECT seq,payload FROM events WHERE session_id=? AND seq>? ORDER BY seq LIMIT ?",
        )?;
        let rows = stmt.query_map(params![sid, after, limit], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (seq, payload) = row?;
            // Go reads only "type" into a struct and ignores errors.
            let kind = gojson::type_field(payload.as_bytes());
            out.push(Record { seq, kind, payload });
        }
        Ok(out)
    }

    /// The session's highest seq, or 0 when its journal is empty (Go's `LastSeq`).
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown session, or [`StoreError::Sql`].
    pub fn last_seq(&self, sid: &str) -> Result<i64, StoreError> {
        self.session(sid)?;
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(seq),0) FROM events WHERE session_id=?",
            [sid],
            |r| r.get(0),
        )?)
    }

    /// Whether anything has happened yet in any session of a project (Go's
    /// `ProjectStarted`). A changed model, access or title ([`SESSION_CHANGED`]) is nothing
    /// that happened: no agent ran. What a deleted session did counts ([`Store::delete_session`]).
    ///
    /// # Errors
    ///
    /// [`StoreError::Sql`].
    pub fn project_started(&self, pid: &str) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM events
\t\t\tWHERE session_id IN (SELECT id FROM sessions WHERE project_id=?1)
\t\t\tAND substr(payload,1,length(?2))<>?2)
\t\t\tOR EXISTS(SELECT 1 FROM project_marks WHERE project_id=?1 AND started)",
            // Every payload begins with its type (`encode_record`).
            [pid, &format!("{{\"type\": \"{SESSION_CHANGED}\"")],
            |r| r.get(0),
        )?)
    }

    /// The saved player snapshot, or `None`.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown session, [`StoreError::Sql`], or
    /// [`StoreError::Corrupt`] if the saved snapshot is not a JSON object or `null`.
    /// For a snapshot of the wrong kind the text is Go's; for bad syntax or a number too
    /// large for `f64` it is Rust's (see `docs/rust/PORTING.md`).
    pub fn player_state(&self, sid: &str) -> Result<Option<Value>, StoreError> {
        self.session(sid)?;
        let payload: Option<String> = self
            .conn
            .query_row(
                "SELECT payload FROM player_states WHERE session_id=?",
                [sid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(payload) = payload else {
            return Ok(None);
        };
        let bytes = payload.as_bytes();
        // Go checks the syntax first, then decodes into map[string]any.
        gojson::check_syntax(bytes).map_err(|err| StoreError::Corrupt(err.to_string()))?;
        let kind = match bytes
            .iter()
            .find(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        {
            Some(b'n') => return Ok(None),
            Some(b'{') => {
                return gojson::decode(bytes)
                    .map(Some)
                    .map_err(|err| StoreError::Corrupt(err.to_string()));
            }
            Some(b'[') => "array",
            Some(b'"') => "string",
            Some(b't' | b'f') => "bool",
            _ => "number",
        };
        Err(StoreError::Corrupt(format!(
            "json: cannot unmarshal {kind} into Go value of type map[string]interface {{}}"
        )))
    }

    /// Keeps a message Go would log, dropping the oldest past [`MAX_WARNINGS`].
    fn warn(&mut self, message: String) {
        if self.warnings.len() >= MAX_WARNINGS {
            self.warnings.remove(0);
        }
        self.warnings.push(message);
    }

    /// Rewrites `sessions/<sid>.jsonl` from the journal when its size disagrees.
    fn repair(&mut self, sid: &str) -> Result<(), StoreError> {
        if !plain_session_id(sid) {
            // Never a path; the journal stays readable and the store still opens.
            self.warn(format!(
                "orchestra app: transcript repair skipped for session id {}, which is not a plain name",
                go_quote(sid)
            ));
            return Ok(());
        }
        let expected: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(length(CAST(payload AS BLOB))+1),0) FROM events WHERE session_id=?",
            [sid],
            |r| r.get(0),
        )?;
        let target = self.transcript_path(sid);
        // Lstat: a symlink is never kept as the mirror, whatever its target's size.
        if let Ok(info) = fs::symlink_metadata(&target)
            && info.is_file()
            && u64::try_from(expected).is_ok_and(|size| size == info.len())
        {
            return Ok(());
        }
        let mut stmt = self
            .conn
            .prepare("SELECT payload FROM events WHERE session_id=? ORDER BY seq")?;
        let mut rows = stmt.query([sid])?;
        let temporary = self.transcripts.join(format!("{sid}.tmp"));
        // Remove whatever is there (a link is removed, not its target), then create a
        // new file: create_new (O_EXCL) fails rather than follow a link planted between.
        match go_remove(&temporary) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => {
                return Err(io_error("remove", &temporary)(err));
            }
            _ => {}
        }
        let mut out = create_private(&temporary).map_err(io_error("open", &temporary))?;
        while let Some(row) = rows.next()? {
            let payload: String = row.get(0)?;
            out.write_all(format!("{payload}\n").as_bytes())
                .map_err(io_error("write", &temporary))?;
        }
        // Go checks the file's Close before renaming. Rust's File can't report a close
        // error, so syncing it brings out any write error still pending at that point.
        out.sync_all().map_err(io_error("close", &temporary))?;
        drop(out);
        fs::rename(&temporary, &target).map_err(io_error("rename", &temporary))
    }

    /// Direct access to the database for tests.
    #[cfg(test)]
    pub(crate) fn connection(&self) -> &Connection {
        &self.conn
    }
}

/// Opens the database on one connection and runs Go's PRAGMAs and schema.
fn open_database(path: &Path) -> Result<Connection, StoreError> {
    // Go's driver opens with READWRITE | CREATE | FULLMUTEX | URI; the store uses its
    // one connection from one thread, so the mutex mode makes no difference.
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_FULL_MUTEX
            | OpenFlags::SQLITE_OPEN_URI,
    )?;
    // Before anything is written.
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > KNOWN_VERSION {
        return Err(StoreError::Newer(version));
    }
    for statement in OPEN_STATEMENTS {
        conn.execute_batch(statement)?;
    }
    Ok(conn)
}

/// The event's `"type"`, or "".
fn event_kind(event: &BTreeMap<String, Value>) -> &str {
    match event.get("type") {
        Some(Value::String(kind)) => kind,
        _ => "",
    }
}

fn scan_session(r: &rusqlite::Row<'_>) -> rusqlite::Result<Session> {
    Ok(Session {
        id: r.get(0)?,
        project_id: r.get(1)?,
        player: r.get(2)?,
        model: r.get(3)?,
        title: r.get(4)?,
        worktree: r.get(5)?,
        backend_session_id: r.get(6)?,
        status: r.get(7)?,
        created: r.get(8)?,
        updated: r.get(9)?,
        permission: r.get(10)?,
        base_commit: r.get(11)?,
        effort: r.get(12)?,
        model_changed: r.get(13)?,
        effort_changed: r.get(14)?,
        archived: r.get(15)?,
    })
}

/// A journal payload as Go's `encodeRecord` builds it: `"type"` first, the other keys
/// sorted, then `"seq"` and `"timestamp"` (which replace any the event had).
///
/// # Errors
///
/// [`UnsupportedNumber`] for NaN or an infinity in the event.
pub fn encode_record(
    event: &BTreeMap<String, Value>,
    seq: i64,
    timestamp: f64,
) -> Result<String, UnsupportedNumber> {
    let mut out = String::from("{");
    let mut member = |key: &str, value: &Value| -> Result<(), UnsupportedNumber> {
        gojson::encode_string(key, &mut out);
        out.push_str(": ");
        gojson::encode(value, &mut out)?;
        out.push_str(", ");
        Ok(())
    };
    if let Some(kind) = event.get("type") {
        member("type", kind)?;
    }
    for (key, value) in event {
        if key != "type" && key != "seq" && key != "timestamp" {
            member(key, value)?;
        }
    }
    out.push_str(&format!("\"seq\": {seq}, \"timestamp\": "));
    gojson::encode_number(timestamp, &mut out)?;
    out.push('}');
    Ok(out)
}

/// Go's `plainSessionID`: whether `sid` can name a file in the sessions folder. Saved
/// ids are lowercase hex (Python's `uuid4().hex`, Go's `RandomHex`), so any other id
/// came from a damaged or edited database and must not become a path: `..`,
/// separators, drive or stream colons and device names are all refused.
fn plain_session_id(sid: &str) -> bool {
    !sid.is_empty() && sid.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// Go's `os.Remove`: the file, or else an empty folder (on Windows also a junction or
/// folder link, which is removed, not its target). When both fail, the folder's error
/// is reported unless `path` is not a folder.
fn go_remove(path: &Path) -> io::Result<()> {
    let Err(file_err) = fs::remove_file(path) else {
        return Ok(());
    };
    if file_err.kind() == io::ErrorKind::NotFound {
        return Err(file_err);
    }
    match fs::remove_dir(path) {
        Ok(()) => Ok(()),
        Err(dir_err) if dir_err.kind() == io::ErrorKind::NotADirectory => Err(file_err),
        Err(dir_err) => Err(dir_err),
    }
}

/// Appends `line` and a newline in one write, creating the file (mode 0o600) if needed.
/// It never writes through a symlink or other non-regular file planted at `path`.
fn append_line(path: &Path, line: &str) -> io::Result<()> {
    let mut file = open_append_no_follow(path)?;
    file.write_all(format!("{line}\n").as_bytes())
}

/// Creates a new file for writing, failing if anything is at `path`; mode 0o600 on
/// Linux and macOS (Go: `O_WRONLY|O_CREATE|O_EXCL`).
fn create_private(path: &Path) -> io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// Go's `os.MkdirAll(dir, 0o700)`.
pub(crate) fn create_private_dir_all(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Go's `os.Mkdir(dir, 0o700)`.
fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(false);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

#[cfg(test)]
#[path = "store_tests.rs"]
pub(crate) mod tests;
