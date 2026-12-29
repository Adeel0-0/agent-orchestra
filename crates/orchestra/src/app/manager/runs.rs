//! Runs: several sessions of one project, coordinated (Go: `internal/app/runs.go`).
//!
//! - race: the same prompt goes to 2-4 agents, each in its own isolated session. When
//!   all finish, each is verified; the user keeps one (merge) and the rest are
//!   discarded.
//! - relay: an implementer works in an isolated session; a reviewer reads the diff in a
//!   read-only session on the same worktree and answers with a verdict; requested
//!   changes go back to the implementer until the reviewer approves or the round limit
//!   is reached; then the result is verified.
//!
//! Any agent slot may name fallbacks: a turn that ends because of a quota or rate limit
//! is retried with the next fallback in a new session on the same worktree.
//!
//! A coordinator (`runs/coordinator.rs`) is a background job on its own thread, and a
//! race has one more thread for each entrant. They are started before any session is
//! created, so a system that can't start a thread refuses the run (see
//! `docs/rust/PORTING.md`).

use std::collections::HashSet;
use std::fmt;
use std::sync::{Arc, Mutex};

use super::jobs::Running;
use super::{ApiError, Manager, Parked, conflict, lock, open_runtime_lock, panic_text, with_store};
use crate::app::gitrun::{GIT_TIMEOUT, git_run};
use crate::app::turns::{first_line, truncate_runes};
use crate::gojson::Value;
use crate::players::Context;
use crate::store::{
    NewSession, RUN_CANCELLED, RUN_DONE, RUN_KEEPING, RUN_KEPT, RUN_RUNNING, Run, RunMember,
    RunState, py_strip,
};

mod coordinator;
mod follow;
mod prompts;
mod request;

use coordinator::{Coordinator, Live};
pub(crate) use prompts::agent_config_pathspecs;
pub(crate) use request::RunRequest;
use request::{Plan, PlayerSpec};

const READ_ONLY: &str = "read-only";

/// Why a run can't go on, in words for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RunError(String);

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RunError {}

impl From<ApiError> for RunError {
    fn from(err: ApiError) -> Self {
        Self(err.to_string())
    }
}

/// Forgets a run's coordinator when it ends, also in a panic, and only then counts its
/// job as done.
struct Registered {
    manager: Arc<Manager>,
    id: String,
    _job: Running,
}

impl Drop for Registered {
    fn drop(&mut self) {
        self.manager.state().runs.remove(&self.id);
    }
}

/// Says that a project's run is being made, until it is saved or its sessions are discarded.
pub(super) struct Making<'a> {
    manager: &'a Manager,
    pid: String,
}

impl Drop for Making<'_> {
    fn drop(&mut self) {
        self.manager.state().making.remove(&self.pid);
    }
}

fn string(s: impl Into<String>) -> Value {
    Value::String(s.into())
}

fn text_or_null(choice: Option<&String>) -> Value {
    choice.map_or(Value::Null, |text| string(text.as_str()))
}

fn member(sid: String, role: &str, slot: i64, spec: &PlayerSpec, worktree: String) -> RunMember {
    RunMember {
        session_id: sid,
        role: role.to_owned(),
        slot,
        player: spec.player.clone(),
        model: spec.model.clone(),
        effort: spec.effort.clone(),
        worktree,
        active: true,
    }
}

impl Manager {
    /// Creates the run's sessions and starts its coordinator (Go: `StartRun`). Sessions
    /// are created before returning, so setup problems (no git, an unknown player) are
    /// reported to the caller instead of failing in the background.
    ///
    /// # Errors
    ///
    /// An unknown project; a 400 without git or a commit, or for a bad agent; a 409
    /// while the project has another run or the server is stopping.
    pub(crate) fn start_run(self: &Arc<Self>, pid: &str, req: RunRequest) -> Result<Run, ApiError> {
        let project = with_store(&self.store, |s| s.project(pid))?;
        let args = ["rev-parse", "--verify", "HEAD"];
        let head = git_run(&project.path, GIT_TIMEOUT, &args).map_err(|_| {
            ApiError::Request("Runs need a git project with at least one commit".to_owned())
        })?;
        // One run at a time per project keeps worktrees, agents and quota use bounded.
        let _one = lock(&self.run_start_mu);
        if with_store(&self.store, |s| s.active_run(pid))?.is_some() {
            return Err(conflict(
                "This project already has a run in progress; wait for it or stop it first",
            ));
        }
        let _making = self.making_run(pid);
        let coordinator = self.park()?;
        let (max_rounds, entrants) = match &req.plan {
            Plan::Race { entrants } => (0, entrants.len()),
            Plan::Relay { max_rounds, .. } => (*max_rounds, 0),
        };
        let threads = (0..entrants)
            .map(|_| self.park())
            .collect::<Result<Vec<Parked>, _>>()?;

        let mut members = Vec::new();
        let created = self
            .create_members(pid, &req, head.trim(), &mut members)
            .and_then(|()| {
                let state = RunState {
                    prompt: req.prompt.clone(),
                    max_rounds,
                    members: members.clone(),
                    ..RunState::default()
                };
                with_store(&self.store, |s| s.create_run(pid, req.plan.kind(), &state))
            });
        let run = match created {
            Ok(run) => run,
            Err(err) => {
                self.discard_members(&members);
                return Err(err);
            }
        };

        let ctx = Context::new();
        let registered = self.register(&run.id, &ctx);
        let c = Coordinator {
            manager: Arc::clone(self),
            ctx,
            id: run.id.clone(),
            pid: pid.to_owned(),
            project: project.path,
            live: Mutex::new(Live {
                status: RUN_RUNNING,
                state: run.state.clone(),
            }),
        };
        let Some(registered) = registered else {
            self.discard_members(&members);
            lock(&c.live).status = RUN_CANCELLED;
            c.save();
            return Err(conflict("Session manager is shutting down"));
        };
        // The parked thread is waiting, so sending cannot fail.
        let _ = coordinator.send(Box::new(move || {
            let _registered = registered;
            Arc::new(c).run(req, threads);
        }));
        Ok(run)
    }

    /// Keeps others from changing the sessions of a run that isn't saved yet. One at a time for
    /// each project.
    pub(super) fn making_run(&self, pid: &str) -> Making<'_> {
        self.state().making.insert(pid.to_owned());
        Making {
            manager: self,
            pid: pid.to_owned(),
        }
    }

    /// Records a run's coordinator and its job; `None` once the manager is closed.
    fn register(self: &Arc<Self>, id: &str, ctx: &Context) -> Option<Registered> {
        let mut state = self.state();
        if state.closed {
            return None;
        }
        state.runs.insert(id.to_owned(), ctx.clone());
        Some(Registered {
            manager: Arc::clone(self),
            id: id.to_owned(),
            // Under the state lock, so `close` can't miss this job.
            _job: self.jobs.start(),
        })
    }

    /// Creates the sessions of a run, adding each to `members` as it exists.
    fn create_members(
        &self,
        pid: &str,
        req: &RunRequest,
        base: &str,
        members: &mut Vec<RunMember>,
    ) -> Result<(), ApiError> {
        let headline = truncate_runes(first_line(py_strip(&req.prompt)), 50);
        let isolated = |spec: &PlayerSpec, title: String, role: &str, slot: i64| {
            let new = NewSession {
                player: &string(spec.player.as_str()),
                model: &text_or_null(spec.model.as_ref()),
                effort: &text_or_null(spec.effort.as_ref()),
                permission: &string("edit"),
                title: &string(title),
            };
            let session = self.create_isolated_session(pid, &new, base)?;
            let worktree = session.worktree.unwrap_or_default();
            Ok::<_, ApiError>(member(session.id, role, slot, spec, worktree))
        };
        match &req.plan {
            Plan::Race { entrants } => {
                for (slot, spec) in (1..).zip(entrants) {
                    let title = format!("Race {slot}/{}: {headline}", entrants.len());
                    members.push(isolated(spec, title, "entrant", slot)?);
                }
            }
            Plan::Relay {
                implementer,
                reviewer,
                ..
            } => {
                let title = format!("Relay: {headline}");
                let implementer = isolated(implementer, title, "implementer", 0)?;
                let worktree = implementer.worktree.clone();
                members.push(implementer);
                let new = NewSession {
                    player: &string(reviewer.player.as_str()),
                    model: &text_or_null(reviewer.model.as_ref()),
                    effort: &text_or_null(reviewer.effort.as_ref()),
                    permission: &string(READ_ONLY),
                    title: &string(format!("Relay review: {headline}")),
                };
                let session = with_store(&self.store, |s| {
                    s.create_session_in(pid, &new, Some(base), Some(&worktree))
                })?;
                members.push(member(session.id, "reviewer", 0, reviewer, worktree));
            }
        }
        Ok(())
    }

    /// Discards the worktrees of a run that could not start. A reviewer shares the
    /// implementer's.
    fn discard_members(self: &Arc<Self>, members: &[RunMember]) {
        for m in members.iter().filter(|m| m.role != "reviewer") {
            if let Err(err) = self.discard(&m.session_id, &Value::Bool(true)) {
                self.log(&format!(
                    "orchestra app: discarding session {} after a failed run setup: {err}",
                    m.session_id
                ));
            }
        }
    }

    /// Stops a running run; its current turns are cancelled (Go: `CancelRun`). A run
    /// that has ended stays as it is.
    ///
    /// # Errors
    ///
    /// A 404 for an unknown run; a 409 for one that is running without a coordinator
    /// in this server.
    pub(crate) fn cancel_run(&self, id: &str) -> Result<(), ApiError> {
        let run = with_store(&self.store, |s| s.run(id))?;
        let ctx = self.state().runs.get(id).cloned();
        match ctx {
            Some(ctx) => ctx.cancel(),
            None if run.status == RUN_RUNNING => {
                return Err(conflict("The run is not active in this server"));
            }
            None => {}
        }
        Ok(())
    }

    /// Keeps one entry of a finished race: its work is committed and merged into the
    /// project, and every other entry is discarded (Go: `KeepRaceEntry`).
    ///
    /// # Errors
    ///
    /// A 400 for a session that isn't an active entry; a 404 for an unknown run; a 409
    /// for a run that isn't a finished race or is being kept already; the commit's and
    /// the merge's errors, after which the race can be kept again.
    pub(crate) fn keep_race_entry(
        self: &Arc<Self>,
        id: &str,
        sid: &Value,
    ) -> Result<Run, ApiError> {
        let keep = match sid {
            Value::String(sid) if !sid.is_empty() => sid.as_str(),
            _ => {
                return Err(ApiError::Request(
                    "session_id must name a race entry".to_owned(),
                ));
            }
        };
        let mut run = with_store(&self.store, |s| s.run(id))?;
        if run.kind != "race" || run.status != RUN_DONE {
            return Err(conflict("Only a finished race can keep an entry"));
        }
        let members = &run.state.members;
        let Some(winner) = members.iter().find(|m| m.session_id == keep && m.active) else {
            return Err(ApiError::Request(
                "session_id is not an active entry of this race".to_owned(),
            ));
        };
        // Claimed, so a second Keep (another tab, a double click) can't merge too.
        if !with_store(&self.store, |s| s.claim_run(id, RUN_DONE, RUN_KEEPING))? {
            return Err(conflict("This race is already being kept"));
        }
        if let Err(err) = self.merge_winner(keep, &run.state.prompt) {
            let released = with_store(&self.store, |s| s.claim_run(id, RUN_KEEPING, RUN_DONE));
            if let Err(release) = released {
                self.log(&format!(
                    "orchestra app: releasing run {id} after a failed keep: {release}"
                ));
            }
            return Err(err);
        }
        // Sessions that share a worktree (a fallback) are closed together.
        let mut handled = HashSet::from([winner.worktree.as_str()]);
        let mut notes = Vec::new();
        for m in members {
            if !handled.insert(&m.worktree) {
                continue;
            }
            if let Err(err) = self.discard(&m.session_id, &Value::Bool(true)) {
                notes.push(format!("Could not discard {}: {err}", m.session_id));
            }
        }
        run.state.notes.append(&mut notes);
        run.state.winner = keep.to_owned();
        with_store(&self.store, |s| {
            s.save_run(id, RUN_KEPT, &run.state)?;
            s.run(id)
        })
    }

    /// Commits what the winner left uncommitted, then merges it.
    fn merge_winner(self: &Arc<Self>, sid: &str, prompt: &str) -> Result<(), ApiError> {
        let state = self.review_state(sid)?;
        if matches!(state.get("dirty"), Some(Value::Number(n)) if *n > 0.0) {
            let headline = truncate_runes(first_line(py_strip(prompt)), 60);
            self.commit(sid, &string(format!("Race winner: {headline}")))?;
        }
        self.merge(sid).map(drop)
    }
}

#[cfg(test)]
#[path = "runs_tests.rs"]
mod tests;
