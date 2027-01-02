//! Archiving and deleting sessions, and taking projects out of the list.

use super::*;
use crate::store::{RunMember, RunState};

impl Fixture {
    fn archive(&self, on: bool) -> Result<Session, ApiError> {
        let sent = Map::from([("archived".to_owned(), Value::Bool(on))]);
        self.manager.change_session(&self.sid, &sent)
    }

    fn delete(&self) -> Result<(), ApiError> {
        self.manager.delete_session(&self.sid)
    }

    fn project_id(&self) -> String {
        self.with_store(|st| st.session(&self.sid)).project_id
    }

    fn exists(&self) -> bool {
        with_store(&self.store, |st| st.session(&self.sid)).is_ok()
    }

    /// What is refused now: archiving, deleting, and removing the project.
    fn refused(&self) -> [String; 3] {
        let pid = self.project_id();
        [
            self.archive(true).map(drop),
            self.delete(),
            self.manager.remove_project(&pid),
        ]
        .map(|result| match result {
            Err(ApiError::Conflict(msg)) => msg,
            other => panic!("not refused: {other:?}"),
        })
    }
}

#[test]
fn a_session_that_is_over_can_be_archived_and_deleted() {
    let f = Fixture::new("remove-done");
    f.player().proceed.set();
    f.start("go");
    f.manager.wait(&f.sid);
    assert!(f.archive(true).unwrap().archived);
    f.start("again");
    f.manager.wait(&f.sid);
    assert!(!f.with_store(|st| st.session(&f.sid)).archived);
    f.delete().unwrap();
    assert!(!f.exists());
    assert!(!f.manager.has_player(&f.sid));
    assert!(matches!(f.delete(), Err(ApiError::NotFound(_))));
    assert!(matches!(
        f.start_err(&f.sid, &s("hello?")),
        ApiError::NotFound(_)
    ));
}

#[test]
fn nothing_goes_while_an_agent_works() {
    let f = Fixture::new("remove-running");
    f.start("long");
    f.player().started.wait();
    for msg in f.refused() {
        assert!(msg.contains("running"), "{msg}");
    }
    assert!(f.exists());
    f.manager.cancel(&f.sid, false).unwrap();
    f.delete().unwrap();
}

/// Its agent may still run, and the folder is blocked until the user says that it doesn't:
/// without the session nobody could.
#[test]
fn nothing_goes_while_a_session_needs_recovery() {
    let f = Fixture::new("remove-blocked");
    f.with_store(|st| st.update_session_status(&f.sid, "cleanup_failed"));
    for msg in f.refused() {
        assert!(msg.contains("leftover processes"), "{msg}");
    }
    // Also when it was merged before.
    f.with_store(|st| {
        st.begin_cleanup(&f.sid)?;
        st.update_session_status(&f.sid, "merged")
    });
    f.refused();
    assert!(f.exists());
}

#[test]
fn a_session_of_a_race_is_kept_for_its_page() {
    let f = Fixture::new("remove-run");
    let pid = f.project_id();
    let state = RunState {
        members: vec![RunMember {
            session_id: f.sid.clone(),
            ..RunMember::default()
        }],
        ..RunState::default()
    };
    let run = f.with_store(|st| st.create_run(&pid, "race", &state));
    f.refused();
    f.with_store(|st| st.save_run(&run.id, "done", &state));
    let Err(ApiError::Conflict(msg)) = f.delete() else {
        panic!("deleted");
    };
    assert!(msg.contains("race or a relay"), "{msg}");
    assert!(f.archive(true).unwrap().archived);
    f.manager.remove_project(&pid).unwrap();
}

#[test]
fn nothing_goes_while_its_project_makes_a_run() {
    let f = Fixture::new("remove-making");
    let making = f.manager.making_run(&f.project_id());
    f.refused();
    drop(making);
    f.delete().unwrap();
}

/// A copy of its own may hold work that is nowhere else.
#[test]
fn a_session_with_its_own_copy_is_merged_or_discarded_first() {
    let f = Fixture::new("remove-copy");
    let (player, mode) = (s("codex"), s("edit"));
    let new = NewSession {
        player: &player,
        model: &Value::Null,
        effort: &Value::Null,
        permission: &mode,
        title: &Value::Null,
    };
    let pid = f.project_id();
    let copy = f.with_store(|st| st.create_session_in(&pid, &new, None, Some("/copy")));
    let Err(ApiError::Conflict(msg)) = f.manager.delete_session(&copy.id) else {
        panic!("deleted");
    };
    assert!(msg.contains("Merge or discard"), "{msg}");
    f.with_store(|st| st.update_session_status(&copy.id, "discarded"));
    f.manager.delete_session(&copy.id).unwrap();
}

/// Who follows the session is told that there is no more, and doesn't wait for ever.
#[test]
fn followers_of_a_deleted_session_are_let_go() {
    let f = Fixture::new("remove-followers");
    let _sub = f.hub.subscribe(&f.store, &f.sid, 0).unwrap();
    assert_eq!(f.hub.subscribers(&f.sid), 1);
    f.delete().unwrap();
    assert_eq!(f.hub.subscribers(&f.sid), 0);
}
