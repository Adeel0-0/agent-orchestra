//! What leaves the lists: archived sessions, deleted ones, and removed projects. The manager
//! decides whether that is allowed now (`app/manager/remove.rs`).

use std::path::Path;
use std::{fs, io};

use rusqlite::params;

use super::{Session, Store, StoreError, go_remove, io_error, is_plain_dir, plain_session_id};
use crate::gojson::Value;

/// `archived_sessions` has the sessions that are out of the list. `project_marks` says of a
/// project that it was removed from the list, and that something has run in it although the
/// session is deleted. Older versions of Orchestra ignore both.
pub(super) const REMOVE_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS archived_sessions (
    session_id TEXT PRIMARY KEY REFERENCES sessions(id));
CREATE TABLE IF NOT EXISTS project_marks (
    project_id TEXT PRIMARY KEY REFERENCES projects(id),
    removed INTEGER NOT NULL DEFAULT 0, started INTEGER NOT NULL DEFAULT 0);
";

/// Every table with rows of a session, in the order they can be deleted.
const TABLES_OF_A_SESSION: [&str; 5] = [
    "events",
    "player_states",
    "cleanup_pending",
    "session_choices",
    "archived_sessions",
];

/// Takes the files of a folder away, and the folder. Nothing in it is a folder; if something
/// is, or can't be removed, that is an error. A link is removed itself and never followed.
fn remove_flat_folder(folder: &Path) -> io::Result<()> {
    if is_plain_dir(folder) {
        for entry in fs::read_dir(folder)? {
            fs::remove_file(entry?.path())?;
        }
    }
    go_remove(folder)
}

/// What isn't there needn't be removed.
fn or_absent(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

impl Store {
    /// Deletes a session for good: its journal, its transcript and its pictures. The files go
    /// first: if one can't be removed, the session is still there and the user can try again.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown session, [`StoreError::Io`] if a file can't be
    /// removed, or [`StoreError::Sql`].
    pub fn delete_session(&mut self, sid: &str) -> Result<(), StoreError> {
        let session = self.session(sid)?;
        let started = self.project_started(&session.project_id)?;
        self.remove_files(sid)?;
        let tx = self.conn.transaction()?;
        if started {
            tx.execute(
                "INSERT INTO project_marks (project_id,started) VALUES (?,1)
                 ON CONFLICT(project_id) DO UPDATE SET started=1",
                [&session.project_id],
            )?;
        }
        for table in TABLES_OF_A_SESSION {
            tx.execute(&format!("DELETE FROM {table} WHERE session_id=?"), [sid])?;
        }
        tx.execute("DELETE FROM sessions WHERE id=?", [sid])?;
        tx.commit()?;
        Ok(())
    }

    fn remove_files(&mut self, sid: &str) -> Result<(), StoreError> {
        // No session of ours has another id, and this one becomes part of a path.
        if !plain_session_id(sid) {
            return Ok(());
        }
        // If the deletion fails after this, the next use writes the transcript again.
        self.checked.remove(sid);
        let pictures = self.attachment_folder(sid);
        let removed = match pictures.parent() {
            Some(all) if fs::symlink_metadata(all).is_ok() && !is_plain_dir(all) => Err(
                io::Error::other("the folder of the pictures is a link, which is not followed"),
            ),
            _ => or_absent(remove_flat_folder(&pictures)),
        };
        removed.map_err(io_error("remove", &pictures))?;
        let transcript = self.transcript_path(sid);
        or_absent(fs::remove_file(&transcript)).map_err(io_error("remove", &transcript))
    }

    /// Takes a project out of the list. Its sessions stay, and come back with it when its
    /// folder is opened again ([`Store::add_project`]) or something begins in it.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown project, or [`StoreError::Sql`].
    pub fn remove_project(&mut self, pid: &str) -> Result<(), StoreError> {
        self.project(pid)?;
        self.conn.execute(
            "INSERT INTO project_marks (project_id,removed) VALUES (?,1)
             ON CONFLICT(project_id) DO UPDATE SET removed=1",
            [pid],
        )?;
        Ok(())
    }

    /// Whether the session belongs to a race or a relay, also one that is over: the page of
    /// that run shows it.
    ///
    /// # Errors
    ///
    /// As [`Store::runs`].
    pub(crate) fn in_a_run(&self, session: &Session) -> Result<bool, StoreError> {
        let runs = self.runs(&session.project_id)?;
        Ok(runs
            .iter()
            .flat_map(|run| &run.state.members)
            .any(|member| member.session_id == session.id))
    }
}

/// Puts a project back into the list, if it was taken out: something begins in it, and nothing
/// may go on where the user doesn't see it. Another window may still show it.
pub(super) fn bring_back(conn: &rusqlite::Connection, pid: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE project_marks SET removed=0 WHERE project_id=?",
        [pid],
    )?;
    Ok(())
}

/// The same for the project of a session.
pub(super) fn bring_back_for(conn: &rusqlite::Connection, sid: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE project_marks SET removed=0
         WHERE project_id=(SELECT project_id FROM sessions WHERE id=?)",
        [sid],
    )?;
    Ok(())
}

/// Puts a session out of the list, or back into it.
pub(super) fn set_archived(
    tx: &rusqlite::Transaction<'_>,
    sid: &str,
    archived: bool,
) -> Result<(), StoreError> {
    let statement = if archived {
        "INSERT OR IGNORE INTO archived_sessions VALUES (?)"
    } else {
        "DELETE FROM archived_sessions WHERE session_id=?"
    };
    tx.execute(statement, params![sid])?;
    Ok(())
}

/// The value of `archived`, from the JSON value sent.
pub(super) fn check_archived(value: &Value) -> Result<bool, StoreError> {
    match value {
        Value::Bool(archived) => Ok(*archived),
        _ => Err(StoreError::Request("archived must be true or false")),
    }
}

#[cfg(test)]
#[path = "remove_tests.rs"]
mod tests;
