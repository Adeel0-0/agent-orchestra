//! Holding folders for a review action (Go: `hold`, `holdFolders` and `folderHold` in
//! `internal/app/review.go`).
//!
//! Every action holds the folders it touches the way a turn does: no turn can start
//! there while the action runs, the action refuses to start while a turn runs, and the
//! folder's engine writer lock is taken so outside agents are kept out too.

use std::fs;
use std::sync::Arc;

use orchestra_platform::gopath::{self, Style};

use super::turn::renew_lease;
use super::{ApiError, BLOCKED_LEASE_SECONDS, Lease, Manager, conflict, lock, open_runtime_lock};
use crate::store::resolve_strict;

/// Go's `errReviewActionRunning`.
pub(super) const REVIEW_ACTION_RUNNING: &str =
    "Verify or another review action is still running in this session. Wait for it to finish.";

/// A review action's reservation of its folders. Dropping it ends the action and
/// releases the writer locks, however the action returned (Go: `defer release()`).
#[must_use = "dropping a hold releases its folders"]
pub(super) struct Hold {
    manager: Arc<Manager>,
    sid: String,
    /// Each lease with its `.orchestra` folder.
    leases: Vec<(Lease, String)>,
    /// Keep, and extend, the writer locks when the hold ends.
    keep: bool,
    /// Whether the hold was recorded in the manager's state.
    recorded: bool,
}

impl std::fmt::Debug for Hold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hold")
            .field("sid", &self.sid)
            .finish_non_exhaustive()
    }
}

impl Hold {
    /// Ends the action but keeps, and extends, the writer locks, as after a failed
    /// turn: something the action started may still be running.
    pub(super) fn keep_locked(mut self) {
        self.keep = true;
    }

    fn release_leases(&self) {
        for (ls, dir) in &self.leases {
            if fs::metadata(dir).is_err() {
                continue; // the folder was deleted with the worktree (discard, merge)
            }
            if let Err(err) = ls.lock.release(&ls.owner, false) {
                self.manager.log(&format!(
                    "orchestra app: writer lock release failed for session {}: {err}",
                    self.sid
                ));
            }
        }
    }

    fn extend_leases(&self) {
        for (ls, _) in &self.leases {
            if !renew_lease(ls, BLOCKED_LEASE_SECONDS) {
                self.manager.log(&format!("orchestra app: could not extend the writer lease of blocked session {}; only Orchestra itself still blocks its folder", self.sid));
            }
        }
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        if self.recorded {
            self.manager.state().holds.remove(&self.sid);
        }
        if self.keep {
            self.extend_leases();
        } else {
            self.release_leases();
        }
    }
}

impl Manager {
    /// Reserves `folders` for one review action of `sid` (Go: `holdFolders`).
    ///
    /// # Errors
    ///
    /// A 409 while a turn or another action of the session runs, or while anything
    /// else holds one of the folders; a 400 for a folder that is missing.
    pub(super) fn hold(
        self: &Arc<Self>,
        sid: &str,
        lease_seconds: i64,
        folders: &[&str],
    ) -> Result<Hold, ApiError> {
        self.settle(sid);
        let _start = lock(&self.start_mu);
        {
            let state = self.state();
            if state.closed {
                return Err(conflict("Session manager is shutting down"));
            }
            if state.turns.get(sid).is_some_and(|t| t.running()) {
                return Err(conflict(
                    "Wait for the running turn to finish, or stop it first",
                ));
            }
            if state.holds.contains_key(sid) {
                return Err(conflict(
                    "Another review action is already running in this session",
                ));
            }
        }
        // Turns and blocked sessions are compared by resolved path, so holds must be
        // too: a data folder reached through a link would otherwise never match.
        let resolved = folders
            .iter()
            .map(|folder| resolve_strict(folder))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| {
                ApiError::Request(
                    "The session or project folder is missing or inaccessible".to_owned(),
                )
            })?;
        // From here an error drops the hold, which releases the leases taken so far.
        let mut hold = Hold {
            manager: Arc::clone(self),
            sid: sid.to_owned(),
            leases: Vec::new(),
            keep: false,
            recorded: false,
        };
        let owner = format!("review-{sid}-{}", self.launch);
        for folder in &resolved {
            self.check_overlap(folder)?;
            let writer = open_runtime_lock(folder, |line| self.log(line))?;
            let acquired = writer
                .acquire(sid, &owner, "local app review", lease_seconds, false)
                .map_err(|err| ApiError::Internal(err.to_string()))?;
            if !acquired {
                return Err(conflict(
                    "The folder's writer lock is held by another agent",
                ));
            }
            let lease = Lease {
                lock: Arc::new(writer),
                owner: owner.clone(),
            };
            let dir = gopath::join(Style::NATIVE, folder, ".orchestra");
            hold.leases.push((lease, dir));
        }
        self.state().holds.insert(sid.to_owned(), resolved);
        hold.recorded = true;
        Ok(hold)
    }

    /// Whether a review action (such as Verify) of `sid` is running (Go: `holding`).
    pub(super) fn holding(&self, sid: &str) -> bool {
        self.state().holds.contains_key(sid)
    }
}
