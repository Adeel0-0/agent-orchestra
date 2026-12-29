//! Changing a session's model, effort, access and title.

use super::*;

fn sent(pairs: &[(&str, Value)]) -> Map {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect()
}

/// What only holds from the next turn on.
fn for_next_turn() -> [Map; 3] {
    [
        sent(&[("model", s("m"))]),
        sent(&[("effort", s("low"))]),
        sent(&[("permission", s("full"))]),
    ]
}

impl Fixture {
    fn change(&self, pairs: &[(&str, Value)]) -> Result<Session, ApiError> {
        self.manager.change_session(&self.sid, &sent(pairs))
    }
}

fn kinds(f: &Fixture) -> Vec<String> {
    f.events().into_iter().map(|rec| rec.kind).collect()
}

/// The next turn's player is made from the changed session, also in a conversation that goes
/// on (it has the agent's own session id).
#[test]
fn the_next_turn_gets_the_change() {
    let f = Fixture::new("change-next");
    f.player().proceed.set();
    f.start("one");
    f.manager.wait(&f.sid);
    let changed = f
        .change(&[
            ("model", s("m2")),
            ("effort", s("xhigh")),
            ("permission", s("read-only")),
        ])
        .unwrap();
    assert_eq!(changed.model.as_deref(), Some("m2"));
    f.start("two");
    f.manager.wait(&f.sid);
    let made = lock(&f.constructed).clone();
    assert_eq!(made.len(), 2);
    assert_eq!(
        (made[0].model.as_deref(), made[0].permission.as_str()),
        (None, "edit")
    );
    let second = &made[1];
    assert_eq!(second.model.as_deref(), Some("m2"));
    assert_eq!(second.effort.as_deref(), Some("xhigh"));
    assert_eq!(second.permission, "read-only");
    assert_eq!(second.backend_session_id.as_deref(), Some("backend-one"));
    // The journal says from where on it holds.
    let kinds = kinds(&f);
    let at = |kind: &str| kinds.iter().rposition(|k| k == kind).unwrap();
    assert!(at("session.changed") < at("message.user"), "{kinds:?}");
    assert_eq!(kinds.iter().filter(|k| *k == "session.changed").count(), 1);
}

/// A message can be refused after the agent for it was made. That agent has the access from
/// before the change, so the next turn must not get it.
#[test]
fn a_refused_message_leaves_no_agent_with_the_old_access() {
    let f = Fixture::new("change-after-refusal");
    f.change(&[("permission", s("full"))]).unwrap();
    let picture = Attachment {
        name: "a.png".to_owned(),
        media_type: "image/png",
        path: "a.png".into(),
    };
    let refused = f.manager.start(&f.sid, &s("look"), &[picture]);
    assert!(refused.is_err(), "this agent can't look at images");
    f.change(&[("permission", s("read-only"))]).unwrap();
    f.player().proceed.set();
    f.start("go");
    f.manager.wait(&f.sid);
    let made = lock(&f.constructed).clone();
    assert_eq!(made.last().unwrap().permission, "read-only");
}

/// While a race or a relay is made, its sessions are there but the run isn't saved yet, so
/// nothing says that they belong to one. That can take minutes, so a change doesn't wait for
/// it, and other projects don't notice.
#[test]
fn a_change_is_refused_while_its_project_makes_a_run() {
    let f = Fixture::new("change-run-start");
    let one_at_a_time = lock(&f.manager.run_start_mu);
    let elsewhere = f.manager.making_run("another project");
    f.change(&[("effort", s("low"))]).unwrap();
    drop(elsewhere);

    let pid = f.with_store(|st| st.session(&f.sid)).project_id;
    let making = f.manager.making_run(&pid);
    f.change(&[("title", s("Not for the next turn"))]).unwrap();
    for change in for_next_turn() {
        let err = f.manager.change_session(&f.sid, &change).unwrap_err();
        assert!(is_conflict(&err), "{change:?}: {err}");
    }
    assert_eq!(f.with_store(|st| st.session(&f.sid)).permission, "edit");
    drop(making);
    f.change(&[("permission", s("full"))]).unwrap();
    drop(one_at_a_time);
}

#[test]
fn while_a_turn_runs_only_the_title_changes() {
    let f = Fixture::new("change-running");
    f.start("go");
    f.player().started.wait();
    for change in for_next_turn() {
        let err = f.manager.change_session(&f.sid, &change).unwrap_err();
        assert!(is_conflict(&err), "{change:?}: {err}");
    }
    // Also with a title beside it: all or nothing.
    let both = [("title", s("New name")), ("permission", s("full"))];
    assert!(is_conflict(&f.change(&both).unwrap_err()));
    assert_eq!(f.with_store(|st| st.session(&f.sid)).title, "New session");
    let renamed = f.change(&[("title", s("New name"))]).unwrap();
    assert_eq!(
        (renamed.title.as_str(), renamed.status.as_str()),
        ("New name", "running")
    );
    assert_eq!(renamed.permission, "edit");
    f.player().proceed.set();
    f.manager.wait(&f.sid);
    assert_eq!(f.status(), "idle");
    f.change(&[("permission", s("full"))]).unwrap();
}

/// The page lets the user go on as soon as it sees the turn's end, which comes a little
/// before the agent's cleanup.
#[test]
fn a_change_waits_for_a_turn_that_is_ending() {
    let f = Fixture::new("change-ending");
    let go_on = f.player().hold_cleanup();
    f.player().proceed.set();
    f.start("go");
    let until = Instant::now() + Duration::from_secs(5);
    while !kinds(&f).contains(&TURN_COMPLETED.to_owned()) {
        assert!(Instant::now() < until, "no end");
        std::thread::sleep(Duration::from_millis(2));
    }
    let waiting = std::thread::scope(|scope| {
        let change = scope.spawn(|| f.change(&[("permission", s("read-only"))]));
        std::thread::sleep(Duration::from_millis(50));
        assert!(!change.is_finished(), "it did not wait");
        go_on.send(()).unwrap();
        change.join().unwrap()
    });
    assert_eq!(waiting.unwrap().permission, "read-only");
}

#[test]
fn a_closed_session_keeps_all_but_its_title() {
    for status in ["merged", "discarded"] {
        let f = Fixture::new(&format!("change-{status}"));
        f.with_store(|st| st.update_session_status(&f.sid, status));
        for change in for_next_turn() {
            let err = f.manager.change_session(&f.sid, &change).unwrap_err();
            assert!(
                is_conflict(&err) && err.to_string().contains(status),
                "{err}"
            );
        }
        assert_eq!(f.change(&[("title", s("Kept"))]).unwrap().title, "Kept");
    }
}

/// A run's coordinator starts the next turn of its sessions at any time.
#[test]
fn sessions_of_a_run_wait_for_its_end() {
    use crate::store::{RUN_DONE, RUN_KEEPING, RUN_RUNNING, RunMember, RunState};
    let f = Fixture::new("change-run");
    let pid = f.with_store(|st| st.session(&f.sid)).project_id;
    let other = f.with_store(|st| Ok(new_session(st, &pid, "codex")));
    let state = RunState {
        members: vec![RunMember {
            session_id: f.sid.clone(),
            ..RunMember::default()
        }],
        ..RunState::default()
    };
    let run = f.with_store(|st| st.create_run(&pid, "race", &state));
    for status in [RUN_RUNNING, RUN_KEEPING] {
        f.with_store(|st| st.save_run(&run.id, status, &state));
        for change in for_next_turn() {
            let err = f.manager.change_session(&f.sid, &change).unwrap_err();
            assert!(is_conflict(&err), "{status} {change:?}: {err}");
        }
        f.change(&[("title", s(status))]).unwrap();
    }
    // Another session of the project isn't held back.
    f.manager
        .change_session(&other, &sent(&[("permission", s("full"))]))
        .unwrap();
    f.with_store(|st| st.save_run(&run.id, RUN_DONE, &state));
    f.change(&[("permission", s("full"))]).unwrap();
}

/// No turn can start between the check and the change: both hold the start lock.
#[test]
fn a_change_and_a_start_do_not_overlap() {
    let f = Fixture::new("change-race");
    f.player().proceed.set();
    std::thread::scope(|scope| {
        let start = lock(&f.manager.start_mu);
        let change = scope.spawn(|| f.change(&[("permission", s("read-only"))]));
        std::thread::sleep(Duration::from_millis(50));
        assert!(!change.is_finished());
        assert_eq!(f.with_store(|st| st.session(&f.sid)).permission, "edit");
        drop(start);
        change.join().unwrap().unwrap();
    });
    // A new title needs no such lock.
    let _start = lock(&f.manager.start_mu);
    f.change(&[("title", s("x"))]).unwrap();
}

/// Whoever follows the session sees the change.
#[test]
fn followers_get_the_change() {
    let f = Fixture::new("change-follow");
    let mut sub = f.hub.subscribe(&f.store, &f.sid, 0).unwrap();
    f.change(&[("title", s("Seen"))]).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let rec = rt.block_on(sub.next()).unwrap();
    assert_eq!(
        (rec.kind.as_str(), field(&rec, "title")),
        ("session.changed", s("Seen"))
    );
    // Nothing new: nothing is journaled.
    f.change(&[("title", s("Seen"))]).unwrap();
    assert_eq!(kinds(&f), ["session.changed"]);
}
