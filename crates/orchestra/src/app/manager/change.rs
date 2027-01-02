//! Changing a session: its model, effort and access from the next turn on, and its title.

use super::{ApiError, Manager, closed_status, conflict, lock, with_store};
use crate::players::Map;
use crate::store::{Session, SessionChange};

const TURN_RUNNING: &str =
    "A turn is running. The model, the effort and the access can be changed when it is over.";
const IN_A_RUN: &str = "This session belongs to a race or a relay that still goes on. The model, the effort and the access can be changed when it is over.";
const RUN_BEING_MADE: &str =
    "A race or a relay is being set up in this project. Try again in a moment.";

impl Manager {
    /// Changes what `sent` names (the body of `PATCH /api/sessions/<sid>`) and journals it.
    /// The next turn's player is made from the changed session; one that runs goes on as it
    /// began, so then only the title can change. It blocks.
    ///
    /// # Errors
    ///
    /// A 404 for an unknown session; a 400 for an invalid value; a 409 for anything but the
    /// title while a turn runs, while the session's run goes on, and for a merged or
    /// discarded session, which can still be archived; for archiving also while it needs
    /// recovery.
    pub(crate) fn change_session(&self, sid: &str, sent: &Map) -> Result<Session, ApiError> {
        let session = with_store(&self.store, |store| store.session(sid))?;
        let change = SessionChange::parse(&session.player, sent)?;
        if change.is_for_next_turn() {
            self.settle(sid);
            // Held until the change is saved, as while a turn starts: one that started in
            // between would run with the old access and show the new one.
            let _start = lock(&self.start_mu);
            self.check_changeable(sid)?;
            if change.archives() {
                let session = with_store(&self.store, |store| store.session(sid))?;
                self.check_at_rest(&session)?;
            }
            self.hub.publish_change(&self.store, sid, &change)?;
            // Made from the session as it was: the next turn needs a new one.
            self.forget_player(sid);
        } else if change.archives() {
            self.settle(sid);
            let _start = lock(&self.start_mu);
            let session = with_store(&self.store, |store| store.session(sid))?;
            self.check_at_rest(&session)?;
            self.hub.publish_change(&self.store, sid, &change)?;
        } else {
            self.hub.publish_change(&self.store, sid, &change)?;
        }
        with_store(&self.store, |store| store.session(sid))
    }

    /// Whether the session's next turn is still to come and nobody else decides about it.
    fn check_changeable(&self, sid: &str) -> Result<(), ApiError> {
        if self.busy(sid) {
            return Err(conflict(TURN_RUNNING));
        }
        let session = with_store(&self.store, |store| store.session(sid))?;
        // Asked before the store is: a run that is saved in between is seen there.
        if self.state().making.contains(&session.project_id) {
            return Err(conflict(RUN_BEING_MADE));
        }
        let in_a_run = with_store(&self.store, |store| store.in_active_run(&session))?;
        if closed_status(&session.status) {
            return Err(ApiError::Conflict(format!(
                "This session was {}; only its title can be changed",
                session.status
            )));
        }
        if in_a_run {
            return Err(conflict(IN_A_RUN));
        }
        Ok(())
    }
}
