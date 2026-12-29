//! Runs: a race or relay that groups several sessions of one project, copied from Go's
//! `internal/app/store_runs.go`.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};

use super::{Session, Store, StoreError, now};
use crate::core::model::random_hex;
use crate::gojson::{self, Fields, UnsupportedNumber, Value};

/// A coordinator is at work.
pub const RUN_RUNNING: &str = "running";
/// It ended; a race can keep an entry.
pub const RUN_DONE: &str = "done";
/// It ended with an error.
pub const RUN_FAILED: &str = "failed";
/// The user or a shutdown stopped it.
pub const RUN_CANCELLED: &str = "cancelled";
/// The server stopped while it was running.
pub const RUN_INTERRUPTED: &str = "interrupted";
/// A race entry was merged.
pub const RUN_KEPT: &str = "kept";
/// A Keep is merging the winner right now.
pub const RUN_KEEPING: &str = "keeping";

const RUN_COLUMNS: &str = "id,project_id,kind,status,state,created,updated";
const UNKNOWN_RUN: &str = "Unknown run";

/// One session in a run. A member replaced by a fallback stays listed, not active.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunMember {
    /// The member's session.
    pub session_id: String,
    /// `entrant`, `implementer` or `reviewer`.
    pub role: String,
    /// The entrant's number, 0 in a relay.
    pub slot: i64,
    /// The player.
    pub player: String,
    /// The model, if one was asked for.
    pub model: Option<String>,
    /// The effort, if one was asked for.
    pub effort: Option<String>,
    /// The folder it works in.
    pub worktree: String,
    /// Whether it still holds its slot.
    pub active: bool,
}

/// One implement-and-review round of a relay.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunRound {
    /// The round, from 1.
    pub round: i64,
    /// The implementer's session.
    pub implementer: String,
    /// The reviewer's session.
    pub reviewer: String,
    /// `approve`, `changes` or `none`.
    pub verdict: String,
    /// The end of the review's text.
    pub review: String,
}

/// A verification result recorded on a run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VerifyOutcome {
    /// Whether the command passed.
    pub ok: bool,
    /// The result in words.
    pub message: String,
}

/// Everything about a run except its id, kind and status.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunState {
    /// The task.
    pub prompt: String,
    /// A relay's round limit, 0 for a race.
    pub max_rounds: i64,
    /// The sessions, in the order they joined.
    pub members: Vec<RunMember>,
    /// A relay's rounds.
    pub rounds: Vec<RunRound>,
    /// The verifications, by session.
    pub verify: BTreeMap<String, VerifyOutcome>,
    /// The kept race entry, or empty.
    pub winner: String,
    /// Why the run failed, or empty.
    pub error: String,
    /// What else the user should know.
    pub notes: Vec<String>,
}

/// One row of the runs table.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// The run id.
    pub id: String,
    /// Its project.
    pub project_id: String,
    /// `race` or `relay`.
    pub kind: String,
    /// One of the `RUN_` statuses.
    pub status: String,
    /// Everything else.
    pub state: RunState,
    /// When it started, in Unix seconds.
    pub created: f64,
    /// When it last changed.
    pub updated: f64,
}

impl RunMember {
    fn json(&self, escape_html: bool) -> String {
        let mut f = Fields::new(escape_html);
        f.text("session_id", &self.session_id);
        f.text("role", &self.role);
        f.integer("slot", self.slot);
        f.text("player", &self.player);
        f.optional("model", self.model.as_deref());
        f.optional("effort", self.effort.as_deref());
        f.text("worktree", &self.worktree);
        f.boolean("active", self.active);
        f.finish()
    }
}

impl RunRound {
    fn json(&self, escape_html: bool) -> String {
        let mut f = Fields::new(escape_html);
        f.integer("round", self.round);
        f.text("implementer", &self.implementer);
        f.text("reviewer", &self.reviewer);
        f.text("verdict", &self.verdict);
        f.text("review", &self.review);
        f.finish()
    }
}

impl VerifyOutcome {
    fn json(&self, escape_html: bool) -> String {
        let mut f = Fields::new(escape_html);
        f.boolean("ok", self.ok);
        f.text("message", &self.message);
        f.finish()
    }
}

fn json_array(items: impl Iterator<Item = String>) -> String {
    format!("[{}]", items.collect::<Vec<_>>().join(","))
}

impl RunState {
    /// Go's JSON for the state: `max_rounds`, `winner` and `error` are left out when
    /// empty.
    fn json(&self, escape_html: bool) -> String {
        let mut verify = Fields::new(escape_html);
        for (sid, outcome) in &self.verify {
            verify.raw(sid, &outcome.json(escape_html));
        }
        let mut f = Fields::new(escape_html);
        f.text("prompt", &self.prompt);
        if self.max_rounds != 0 {
            f.integer("max_rounds", self.max_rounds);
        }
        let members = self.members.iter().map(|m| m.json(escape_html));
        f.raw("members", &json_array(members));
        let rounds = self.rounds.iter().map(|r| r.json(escape_html));
        f.raw("rounds", &json_array(rounds));
        f.raw("verify", &verify.finish());
        if !self.winner.is_empty() {
            f.text("winner", &self.winner);
        }
        if !self.error.is_empty() {
            f.text("error", &self.error);
        }
        f.texts("notes", &self.notes);
        f.finish()
    }

    /// Reads a stored state as Go's `json.Unmarshal` does: missing and null members are
    /// empty, unknown ones are ignored.
    fn decode(raw: &str) -> Result<Self, StoreError> {
        let value = gojson::decode(raw.as_bytes())
            .map_err(|err| StoreError::Corrupt(format!("saved run: {err}")))?;
        let mut m = Members::of(value)?;
        Ok(Self {
            prompt: m.text("prompt")?,
            max_rounds: m.integer("max_rounds")?,
            members: m.list("members", |v| {
                let mut m = Members::of(v)?;
                Ok(RunMember {
                    session_id: m.text("session_id")?,
                    role: m.text("role")?,
                    slot: m.integer("slot")?,
                    player: m.text("player")?,
                    model: m.optional("model")?,
                    effort: m.optional("effort")?,
                    worktree: m.text("worktree")?,
                    active: m.boolean("active")?,
                })
            })?,
            rounds: m.list("rounds", |v| {
                let mut m = Members::of(v)?;
                Ok(RunRound {
                    round: m.integer("round")?,
                    implementer: m.text("implementer")?,
                    reviewer: m.text("reviewer")?,
                    verdict: m.text("verdict")?,
                    review: m.text("review")?,
                })
            })?,
            verify: Members::of(m.take("verify"))?
                .0
                .into_iter()
                .map(|(sid, v)| {
                    let mut m = Members::of(v)?;
                    let outcome = VerifyOutcome {
                        ok: m.boolean("ok")?,
                        message: m.text("message")?,
                    };
                    Ok((sid, outcome))
                })
                .collect::<Result<_, StoreError>>()?,
            winner: m.text("winner")?,
            error: m.text("error")?,
            notes: m.list("notes", |mut v| match v {
                Value::Null => Ok(String::new()),
                Value::String(ref mut text) => Ok(std::mem::take(text)),
                _ => Err(wrong_type("notes")),
            })?,
        })
    }
}

impl Run {
    /// The API's JSON for the run.
    ///
    /// # Errors
    ///
    /// [`UnsupportedNumber`] for a time that isn't a number.
    pub(crate) fn json(&self) -> Result<String, UnsupportedNumber> {
        let mut f = Fields::new(false);
        f.text("id", &self.id);
        f.text("project_id", &self.project_id);
        f.text("kind", &self.kind);
        f.text("status", &self.status);
        f.raw("state", &self.state.json(false));
        f.number("created", self.created)?;
        f.number("updated", self.updated)?;
        Ok(f.finish())
    }
}

fn wrong_type(key: &str) -> StoreError {
    StoreError::Corrupt(format!("saved run: {key} has the wrong type"))
}

/// The members of a stored object, taken one by one.
struct Members(BTreeMap<String, Value>);

impl Members {
    fn of(value: Value) -> Result<Self, StoreError> {
        if value == Value::Null {
            return Ok(Self(BTreeMap::new()));
        }
        value
            .into_object()
            .map(Self)
            .ok_or_else(|| StoreError::Corrupt("saved run: an object was expected".to_owned()))
    }

    fn take(&mut self, key: &str) -> Value {
        self.0.remove(key).unwrap_or(Value::Null)
    }

    fn optional(&mut self, key: &str) -> Result<Option<String>, StoreError> {
        match self.take(key) {
            Value::Null => Ok(None),
            Value::String(ref mut text) => Ok(Some(std::mem::take(text))),
            _ => Err(wrong_type(key)),
        }
    }

    fn text(&mut self, key: &str) -> Result<String, StoreError> {
        Ok(self.optional(key)?.unwrap_or_default())
    }

    fn boolean(&mut self, key: &str) -> Result<bool, StoreError> {
        match self.take(key) {
            Value::Null => Ok(false),
            Value::Bool(b) => Ok(b),
            _ => Err(wrong_type(key)),
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "only whole numbers below 2^53 are converted"
    )]
    fn integer(&mut self, key: &str) -> Result<i64, StoreError> {
        const EXACT: f64 = 9_007_199_254_740_992.0;
        match self.take(key) {
            Value::Null => Ok(0),
            Value::Number(n) if n.fract() == 0.0 && n.abs() < EXACT => Ok(n as i64),
            _ => Err(wrong_type(key)),
        }
    }

    fn list<T>(
        &mut self,
        key: &str,
        read: impl Fn(Value) -> Result<T, StoreError>,
    ) -> Result<Vec<T>, StoreError> {
        match self.take(key) {
            Value::Null => Ok(Vec::new()),
            Value::Array(ref mut items) => std::mem::take(items).into_iter().map(read).collect(),
            _ => Err(wrong_type(key)),
        }
    }
}

/// A row of the runs table whose state isn't decoded yet.
type RawRun = (Run, String);

fn scan_run(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawRun> {
    let run = Run {
        id: r.get(0)?,
        project_id: r.get(1)?,
        kind: r.get(2)?,
        status: r.get(3)?,
        state: RunState::default(),
        created: r.get(5)?,
        updated: r.get(6)?,
    };
    Ok((run, r.get(4)?))
}

fn with_state((mut run, raw): RawRun) -> Result<Run, StoreError> {
    run.state = RunState::decode(&raw)?;
    Ok(run)
}

impl Store {
    /// Inserts a running run (Go: `CreateRun`).
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown project, or [`StoreError::Sql`].
    pub fn create_run(
        &mut self,
        pid: &str,
        kind: &str,
        state: &RunState,
    ) -> Result<Run, StoreError> {
        self.project(pid)?;
        let (id, created) = (random_hex(16), now());
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO runs VALUES (?,?,?,?,?,?,?)",
            params![
                id,
                pid,
                kind,
                RUN_RUNNING,
                state.json(true),
                created,
                created
            ],
        )?;
        tx.commit()?;
        self.run(&id)
    }

    /// Replaces a run's status and state (Go: `SaveRun`).
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown run, or [`StoreError::Sql`].
    pub fn save_run(&mut self, id: &str, status: &str, state: &RunState) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        let changed = tx.execute(
            "UPDATE runs SET status=?,state=?,updated=? WHERE id=?",
            params![status, state.json(true), now(), id],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(UNKNOWN_RUN));
        }
        tx.commit()?;
        Ok(())
    }

    /// One run (Go: `Run`).
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] ("Unknown run"), [`StoreError::Corrupt`] for a state
    /// that can't be read, or [`StoreError::Sql`].
    pub fn run(&self, id: &str) -> Result<Run, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {RUN_COLUMNS} FROM runs WHERE id=?"),
                [id],
                scan_run,
            )
            .optional()?
            .ok_or(StoreError::NotFound(UNKNOWN_RUN))
            .and_then(with_state)
    }

    /// A project's runs, newest first (Go: `Runs`).
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown project; otherwise as [`Store::run`].
    pub fn runs(&self, pid: &str) -> Result<Vec<Run>, StoreError> {
        self.project(pid)?;
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {RUN_COLUMNS} FROM runs WHERE project_id=? ORDER BY created DESC"
        ))?;
        stmt.query_map([pid], scan_run)?
            .map(|row| with_state(row?))
            .collect()
    }

    /// Moves a run from one status to another atomically; false when it was not in
    /// `from`, because someone else claimed it first (Go: `ClaimRun`).
    ///
    /// # Errors
    ///
    /// [`StoreError::Sql`].
    pub fn claim_run(&mut self, id: &str, from: &str, to: &str) -> Result<bool, StoreError> {
        let tx = self.conn.transaction()?;
        let changed = tx.execute(
            "UPDATE runs SET status=?,updated=? WHERE id=? AND status=?",
            params![to, now(), id, from],
        )?;
        tx.commit()?;
        Ok(changed == 1)
    }

    /// The project's run in progress, if any (Go: `ActiveRun`).
    ///
    /// # Errors
    ///
    /// [`StoreError::Sql`].
    pub fn active_run(&self, pid: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM runs WHERE project_id=? AND status IN (?,?) LIMIT 1",
                [pid, RUN_RUNNING, RUN_KEEPING],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Whether the session belongs to a run that still goes on ([`Store::active_run`]). A
    /// member that a fallback replaced belongs to it too.
    ///
    /// # Errors
    ///
    /// As [`Store::run`].
    pub fn in_active_run(&self, session: &Session) -> Result<bool, StoreError> {
        let Some(id) = self.active_run(&session.project_id)? else {
            return Ok(false);
        };
        let members = self.run(&id)?.state.members;
        Ok(members.iter().any(|m| m.session_id == session.id))
    }

    /// Go's `interruptRuns`: runs that were running when the server stopped.
    pub(super) fn interrupt_runs(&mut self) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE runs SET status=?,updated=? WHERE status=?",
            params![RUN_INTERRUPTED, now(), RUN_RUNNING],
        )?;
        // A Keep cut short by a restart: the race finished, so it can be kept again.
        tx.execute(
            "UPDATE runs SET status=?,updated=? WHERE status=?",
            params![RUN_DONE, now(), RUN_KEEPING],
        )?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "runs_tests.rs"]
mod tests;
