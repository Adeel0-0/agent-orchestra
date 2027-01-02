//! Archiving and deleting a session, and taking a project out of the list: whether it is
//! allowed now. What is saved is changed in `store/remove.rs`.

use super::{ApiError, Manager, closed_status, conflict, lock, with_store};
use crate::store::Session;

const TURN_RUNNING: &str = "A turn is running. Stop it first, or wait until it is over.";
const REVIEW_RUNNING: &str =
    "A review action (commit, merge, verify...) is running. Wait until it is over.";
const NEEDS_RECOVERY: &str =
    "An agent may still be running here. Stop leftover processes and confirm that first.";
const RUN_GOES_ON: &str =
    "A race or a relay is running here. Stop it first, or wait until it is over.";
const IN_A_RUN: &str = "This session belongs to a race or a relay, whose page shows it. It can't be deleted, but archived.";
const OWN_COPY: &str = "This session has its own copy of the project, which may hold work that is nowhere else. Merge or discard it first.";

impl Manager {
    /// Deletes a session for good ([`crate::store::Store::delete_session`]). It blocks.
    ///
    /// # Errors
    ///
    /// A 404 for an unknown session; a 409 while it works or needs recovery, if it belongs to
    /// a race or a relay, and if its own copy of the project was neither merged nor discarded;
    /// a 500 if its files can't be removed.
    pub(crate) fn delete_session(&self, sid: &str) -> Result<(), ApiError> {
        self.settle(sid);
        // No turn and no review action of any session starts until it is gone.
        let _start = lock(&self.start_mu);
        let session = with_store(&self.store, |store| store.session(sid))?;
        self.check_at_rest(&session)?;
        if with_store(&self.store, |store| store.in_a_run(&session))? {
            return Err(conflict(IN_A_RUN));
        }
        if session.worktree.as_ref().is_some_and(|w| !w.is_empty())
            && !closed_status(&session.status)
        {
            return Err(conflict(OWN_COPY));
        }
        self.hub.delete_session(&self.store, sid)?;
        let mut state = self.state();
        state.players.remove(sid);
        state.snap_rev.remove(sid);
        state.permissions.remove(sid);
        state.turns.remove(sid);
        Ok(())
    }

    /// Takes a project out of the list; nothing of it is deleted. It blocks.
    ///
    /// # Errors
    ///
    /// A 404 for an unknown project; a 409 while anything in it works or needs recovery: the
    /// user could not see it any more.
    pub(crate) fn remove_project(&self, pid: &str) -> Result<(), ApiError> {
        let sessions = with_store(&self.store, |store| store.sessions(pid))?;
        for session in &sessions {
            self.settle(&session.id);
        }
        let _start = lock(&self.start_mu);
        for session in with_store(&self.store, |store| store.sessions(pid))? {
            self.check_at_rest(&session)?;
        }
        let making = self.state().making.contains(pid);
        if making || with_store(&self.store, |store| store.active_run(pid))?.is_some() {
            return Err(conflict(RUN_GOES_ON));
        }
        with_store(&self.store, |store| store.remove_project(pid))
    }

    /// Whether nothing goes on in the session and nothing is left to confirm. The start lock is
    /// held, so this stays true.
    pub(super) fn check_at_rest(&self, session: &Session) -> Result<(), ApiError> {
        if self.busy(&session.id) {
            return Err(conflict(TURN_RUNNING));
        }
        if self.holding(&session.id) {
            return Err(conflict(REVIEW_RUNNING));
        }
        if with_store(&self.store, |store| store.blocked(&session.id))? {
            return Err(conflict(NEEDS_RECOVERY));
        }
        // Asked before the store is: a run that is saved in between is seen there.
        let making = self.state().making.contains(&session.project_id);
        if making || with_store(&self.store, |store| store.in_active_run(session))? {
            return Err(conflict(RUN_GOES_ON));
        }
        Ok(())
    }
}
