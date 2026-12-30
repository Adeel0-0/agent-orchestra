//! Runs in the store. Go has no test of `store_runs.go` alone: its run tests cover it
//! through the manager. The expected JSON is what Go's `json.Marshal` writes for the
//! same structs; `TestAppRunsMatch` compares the stored rows with Go's.

use super::*;
use crate::store::tests::open_store;

struct Fixture {
    store: Store,
    pid: String,
    data: std::path::PathBuf,
    root: std::path::PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("orchestra-runs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let data = root.join("data");
        let mut store = open_store(&data);
        let path = Value::String(project.to_string_lossy().into_owned());
        let pid = store.add_project(&path).unwrap().id;
        Self {
            store,
            pid,
            data,
            root,
        }
    }

    fn stored(&self, id: &str) -> String {
        self.store
            .connection()
            .query_row("SELECT state FROM runs WHERE id=?", [id], |r| r.get(0))
            .unwrap()
    }

    fn set_state(&self, id: &str, state: &str) {
        self.store
            .connection()
            .execute("UPDATE runs SET state=? WHERE id=?", [state, id])
            .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn full_state() -> RunState {
    RunState {
        prompt: "Fix <a> & \"b\"\u{2028}".to_owned(),
        max_rounds: 3,
        members: vec![
            RunMember {
                session_id: "s1".to_owned(),
                role: "implementer".to_owned(),
                slot: 0,
                player: "codex".to_owned(),
                model: None,
                effort: Some("max".to_owned()),
                worktree: "D:\\w".to_owned(),
                active: true,
            },
            RunMember {
                session_id: "s2".to_owned(),
                role: "reviewer".to_owned(),
                slot: 2,
                player: "claude".to_owned(),
                model: Some("m<1>".to_owned()),
                effort: None,
                worktree: "D:\\w".to_owned(),
                active: false,
            },
        ],
        rounds: vec![RunRound {
            round: 1,
            implementer: "s1".to_owned(),
            reviewer: "s2".to_owned(),
            verdict: "approve".to_owned(),
            review: "ok".to_owned(),
        }],
        verify: BTreeMap::from([
            (
                "s2".to_owned(),
                VerifyOutcome {
                    ok: false,
                    message: "no".to_owned(),
                },
            ),
            (
                "s1".to_owned(),
                VerifyOutcome {
                    ok: true,
                    message: "yes".to_owned(),
                },
            ),
        ]),
        winner: "s1".to_owned(),
        error: "bad".to_owned(),
        notes: vec!["n".to_owned()],
    }
}

/// Go stores `json.Marshal(state)`: fields in order, empty lists as `[]`, `max_rounds`,
/// `winner` and `error` left out when empty, `<`, `>` and `&` escaped, and `verify`
/// sorted by session.
#[test]
fn the_state_is_stored_as_go_writes_it() {
    let mut f = Fixture::new("stored");
    let plain = RunState {
        prompt: "x".to_owned(),
        ..RunState::default()
    };
    let run = f.store.create_run(&f.pid, "race", &plain).unwrap();
    assert_eq!(
        f.stored(&run.id),
        r#"{"prompt":"x","members":[],"rounds":[],"verify":{},"notes":[]}"#
    );
    f.store.save_run(&run.id, "failed", &full_state()).unwrap();
    assert_eq!(
        f.stored(&run.id),
        concat!(
            r#"{"prompt":"Fix \u003ca\u003e \u0026 \"b\"\u2028","max_rounds":3,"#,
            r#""members":[{"session_id":"s1","role":"implementer","slot":0,"player":"codex","model":null,"effort":"max","worktree":"D:\\w","active":true},"#,
            r#"{"session_id":"s2","role":"reviewer","slot":2,"player":"claude","model":"m\u003c1\u003e","effort":null,"worktree":"D:\\w","active":false}],"#,
            r#""rounds":[{"round":1,"implementer":"s1","reviewer":"s2","verdict":"approve","review":"ok"}],"#,
            r#""verify":{"s1":{"ok":true,"message":"yes"},"s2":{"ok":false,"message":"no"}},"#,
            r#""winner":"s1","error":"bad","notes":["n"]}"#
        )
    );
}

/// What was saved is read back, also after a restart.
#[test]
fn a_run_reads_back_as_saved() {
    let mut f = Fixture::new("read-back");
    let run = f
        .store
        .create_run(&f.pid, "relay", &RunState::default())
        .unwrap();
    assert_eq!(
        (run.status.as_str(), run.kind.as_str()),
        ("running", "relay")
    );
    assert_eq!(
        (run.project_id.as_str(), run.id.len()),
        (f.pid.as_str(), 32)
    );
    assert!(run.created > 1.0 && run.created.to_bits() == run.updated.to_bits());
    f.store.save_run(&run.id, "done", &full_state()).unwrap();
    let saved = f.store.run(&run.id).unwrap();
    assert_eq!(
        (saved.status.as_str(), &saved.state),
        ("done", &full_state())
    );
    assert!(saved.updated >= saved.created);
    let placeholder = open_store(&f.root.join("other"));
    std::mem::replace(&mut f.store, placeholder)
        .close()
        .unwrap();
    f.store = open_store(&f.data);
    assert_eq!(f.store.run(&run.id).unwrap(), saved);
}

/// The API's JSON for a run: the same fields without HTML escaping.
#[test]
fn a_run_is_shown_without_html_escaping() {
    let run = Run {
        id: "r".to_owned(),
        project_id: "p".to_owned(),
        kind: "race".to_owned(),
        status: "done".to_owned(),
        state: RunState {
            prompt: "<a>".to_owned(),
            ..RunState::default()
        },
        created: 1.5,
        updated: 2.0,
    };
    assert_eq!(
        run.json().unwrap(),
        concat!(
            r#"{"id":"r","project_id":"p","kind":"race","status":"done","#,
            r#""state":{"prompt":"<a>","members":[],"rounds":[],"verify":{},"notes":[]},"#,
            r#""created":1.5,"updated":2}"#
        )
    );
}

#[test]
fn runs_are_listed_newest_first() {
    let mut f = Fixture::new("list");
    assert_eq!(f.store.runs(&f.pid).unwrap(), []);
    let state = RunState::default();
    let ids: Vec<String> = (0..3)
        .map(|_| f.store.create_run(&f.pid, "race", &state).unwrap().id)
        .collect();
    for (i, id) in ids.iter().enumerate() {
        f.store
            .connection()
            .execute(
                "UPDATE runs SET created=? WHERE id=?",
                params![[2, 3, 1][i], id],
            )
            .unwrap();
    }
    let listed: Vec<String> = f
        .store
        .runs(&f.pid)
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(listed, [ids[1].clone(), ids[0].clone(), ids[2].clone()]);
}

#[test]
fn unknown_runs_and_projects_are_not_found() {
    let mut f = Fixture::new("unknown");
    let state = RunState::default();
    let text = |err: StoreError| match err {
        StoreError::NotFound(text) => text,
        other => panic!("{other:?}"),
    };
    assert_eq!(text(f.store.run("nope").unwrap_err()), "Unknown run");
    assert_eq!(
        text(f.store.save_run("nope", "done", &state).unwrap_err()),
        "Unknown run"
    );
    assert_eq!(text(f.store.runs("nope").unwrap_err()), "Unknown project");
    assert_eq!(
        text(f.store.create_run("nope", "race", &state).unwrap_err()),
        "Unknown project"
    );
}

/// Go: `ClaimRun` and `ActiveRun`: only one caller moves a run on, and a run being kept
/// still counts as active.
#[test]
fn a_run_is_claimed_once_and_is_active_until_it_ends() {
    let mut f = Fixture::new("claim");
    assert_eq!(f.store.active_run(&f.pid).unwrap(), None);
    let id = f
        .store
        .create_run(&f.pid, "race", &RunState::default())
        .unwrap()
        .id;
    assert_eq!(f.store.active_run(&f.pid).unwrap(), Some(id.clone()));
    assert!(!f.store.claim_run(&id, RUN_DONE, RUN_KEEPING).unwrap());
    f.store
        .save_run(&id, RUN_DONE, &RunState::default())
        .unwrap();
    assert_eq!(f.store.active_run(&f.pid).unwrap(), None);
    assert!(f.store.claim_run(&id, RUN_DONE, RUN_KEEPING).unwrap());
    assert!(!f.store.claim_run(&id, RUN_DONE, RUN_KEEPING).unwrap());
    assert_eq!(f.store.active_run(&f.pid).unwrap(), Some(id));
    assert_eq!(f.store.active_run("other").unwrap(), None);
}

/// Go's `json.Unmarshal` into the struct: missing and null members are empty, other
/// members are ignored, and a wrong type is an error.
#[test]
fn saved_states_are_read_as_go_reads_them() {
    let mut f = Fixture::new("decode");
    let id = f
        .store
        .create_run(&f.pid, "race", &RunState::default())
        .unwrap()
        .id;
    for empty in [
        "{}",
        "null",
        r#"{"prompt":null,"members":null,"verify":null,"x":1}"#,
    ] {
        f.set_state(&id, empty);
        assert_eq!(
            f.store.run(&id).unwrap().state,
            RunState::default(),
            "{empty}"
        );
    }
    f.set_state(&id, r#"{"members":[{"session_id":"s","slot":2},null]}"#);
    let members = f.store.run(&id).unwrap().state.members;
    assert_eq!((members[0].session_id.as_str(), members[0].slot), ("s", 2));
    assert_eq!(members[1], RunMember::default());
    for bad in [
        "[]",
        "{",
        r#"{"prompt":1}"#,
        r#"{"members":{}}"#,
        r#"{"members":[1]}"#,
        r#"{"max_rounds":1.5}"#,
        r#"{"notes":[1]}"#,
        r#"{"verify":{"s":{"ok":"yes"}}}"#,
    ] {
        f.set_state(&id, bad);
        assert!(
            matches!(f.store.run(&id), Err(StoreError::Corrupt(_))),
            "{bad} was read"
        );
        assert!(f.store.runs(&f.pid).is_err());
    }
}

/// A run saved by 0.1.0 has no effort for its agents.
#[test]
fn a_run_of_version_0_1_0_reads_without_an_effort() {
    let state = RunState::decode(
        r#"{"prompt":"x","members":[{"session_id":"s1","role":"entrant","slot":1,"player":"codex","model":null,"worktree":"w","active":true}],"rounds":[],"verify":{},"notes":[]}"#,
    )
    .unwrap();
    assert_eq!(state.members[0].effort, None);
}
