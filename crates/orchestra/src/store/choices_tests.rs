use super::*;
use crate::store::NewSession;
use crate::store::projects::tests::{Layout, text};

fn sent(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect()
}

fn session_of(f: &mut Layout, player: &str, model: Value, effort: Value) -> Session {
    let pid = f.add_project().id;
    let new = NewSession {
        player: &text(player),
        model: &model,
        effort: &effort,
        permission: &text("edit"),
        title: &Value::Null,
    };
    f.store().create_session(&pid, &new, None).unwrap()
}

fn change(f: &mut Layout, s: &Session, pairs: &[(&str, Value)]) -> Option<Record> {
    let change = SessionChange::parse(&s.player, &sent(pairs)).unwrap();
    f.store().change_session(&s.id, &change).unwrap()
}

fn refused(player: &str, pairs: &[(&str, Value)]) -> String {
    match SessionChange::parse(player, &sent(pairs)) {
        Err(StoreError::Request(msg)) => msg.to_owned(),
        other => panic!("{player} {pairs:?}: {other:?}"),
    }
}

#[test]
fn a_session_keeps_its_effort_after_a_restart() {
    let mut f = Layout::new("effort");
    let with = session_of(&mut f, "codex", Value::Null, text("ultra"));
    let without = session_of(&mut f, "claude", Value::Null, Value::Null);
    assert_eq!(with.effort.as_deref(), Some("ultra"));
    assert!(!with.model_changed && !with.effort_changed);
    f.reopen();
    assert_eq!(f.store().session(&with.id).unwrap(), with);
    assert_eq!(f.store().session(&without.id).unwrap().effort, None);
    let listed = f.store().sessions(&with.project_id).unwrap();
    let found = listed.iter().find(|s| s.id == with.id).unwrap();
    assert_eq!(found, &with);
}

#[test]
fn an_agent_takes_only_the_efforts_it_knows() {
    for (player, effort, ok) in [
        ("codex", "ultra", true),
        ("codex", "minimal", true),
        ("claude", "max", true),
        ("claude", "ultra", false),
        ("antigravity", "xhigh", true),
        ("antigravity", "none", false),
        ("claude", "High", false),
        ("claude", "", false),
        ("claude", "--resume", false),
    ] {
        let value = text(effort);
        assert_eq!(
            check_effort(player, &value).is_ok(),
            ok,
            "{player} {effort}"
        );
    }
    assert!(check_effort("claude", &Value::Number(1.0)).is_err());
    assert!(check_effort("openrouter", &Value::Null).is_ok());
    assert_eq!(
        refused("openrouter", &[("effort", text("low"))]),
        "OpenRouter has no effort to choose"
    );
}

#[test]
fn a_model_that_reads_as_an_option_is_refused() {
    for bad in [
        "-c",
        "--resume",
        "",
        "  ",
        "a\nb",
        "a\u{0}b",
        &"x".repeat(257),
    ] {
        assert_eq!(
            refused("claude", &[("model", text(bad))]),
            BAD_MODEL,
            "{bad:?}"
        );
    }
    // One that no list has is allowed.
    for good in [
        "my-model",
        "a/b:free",
        "claude-opus-4-6[1m]",
        &"x".repeat(256),
    ] {
        assert!(SessionChange::parse("claude", &sent(&[("model", text(good))])).is_ok());
    }
    assert_eq!(
        refused("openrouter", &[("model", Value::Null)]),
        MODEL_NEEDED
    );
}

#[test]
fn wrong_values_are_refused() {
    assert_eq!(
        refused("codex", &[("permission", text("root"))]),
        UNKNOWN_MODE
    );
    assert_eq!(
        refused("codex", &[("permission", Value::Null)]),
        UNKNOWN_MODE
    );
    let long = "x".repeat(201);
    for bad in [
        text(""),
        text(" \t "),
        text("a\nb"),
        text("a\u{1b}[2Jb"),
        text(&long),
        Value::Null,
        Value::Bool(true),
    ] {
        assert_eq!(
            refused("codex", &[("title", bad.clone())]),
            NEW_TITLE,
            "{bad:?}"
        );
    }
    assert!(refused("codex", &[]).starts_with("Send at least one"));
}

#[test]
fn a_change_is_saved_and_journaled_together() {
    let mut f = Layout::new("change");
    let s = session_of(&mut f, "claude", text("opus"), text("max"));
    let record = change(
        &mut f,
        &s,
        &[
            ("model", text("sonnet")),
            ("effort", Value::Null),
            ("permission", text("read-only")),
            ("title", text("  Fix the parser ")),
        ],
    )
    .unwrap();
    assert_eq!((record.seq, record.kind.as_str()), (1, "session.changed"));
    assert!(
        record.payload.starts_with(
            r#"{"type": "session.changed", "effort": null, "model": "sonnet", "permission": "read-only", "title": "Fix the parser", "seq": 1, "#
        ),
        "{}",
        record.payload
    );
    let now = f.store().session(&s.id).unwrap();
    assert_eq!(now.model.as_deref(), Some("sonnet"));
    assert_eq!(
        (now.effort.as_deref(), now.permission.as_str()),
        (None, "read-only")
    );
    assert_eq!(now.title, "Fix the parser");
    assert_eq!(now.updated, s.updated, "the order of the sessions stays");
    assert!(now.model_changed && now.effort_changed);
    // The transcript has the event too, also after a restart.
    let transcript = f.store().transcript_path(&s.id);
    assert_eq!(
        std::fs::read_to_string(transcript).unwrap(),
        format!("{}\n", record.payload)
    );
    f.reopen();
    assert_eq!(f.store().session(&s.id).unwrap(), now);
}

#[test]
fn only_what_changes_is_journaled() {
    let mut f = Layout::new("unchanged");
    let s = session_of(&mut f, "claude", text("opus"), Value::Null);
    let same = [
        ("model", text("opus")),
        ("permission", text("edit")),
        ("effort", Value::Null),
    ];
    assert_eq!(change(&mut f, &s, &same), None);
    assert_eq!(f.store().last_seq(&s.id).unwrap(), 0);
    let record = change(
        &mut f,
        &s,
        &[("model", text("opus")), ("permission", text("full"))],
    );
    let payload = record.unwrap().payload;
    assert!(payload.contains(r#""permission": "full""#), "{payload}");
    assert!(
        !payload.contains("model") && !payload.contains("effort"),
        "{payload}"
    );
    let now = f.store().session(&s.id).unwrap();
    assert!(!now.model_changed && !now.effort_changed);
}

#[test]
fn going_back_to_the_agents_own_model_is_remembered() {
    let mut f = Layout::new("own-model");
    let s = session_of(&mut f, "codex", Value::Null, Value::Null);
    change(&mut f, &s, &[("model", text("m"))]);
    change(&mut f, &s, &[("model", Value::Null)]);
    let now = f.store().session(&s.id).unwrap();
    assert_eq!(
        (now.model, now.model_changed, now.effort_changed),
        (None, true, false)
    );
    // Another change doesn't lose it.
    change(&mut f, &s, &[("effort", text("low"))]);
    let now = f.store().session(&s.id).unwrap();
    assert!(now.model_changed && now.effort_changed);
}

/// Where a project pushes is recorded before its first turn. A change before that turn
/// must not look like one.
#[test]
fn a_change_does_not_start_the_project() {
    let mut f = Layout::new("not-started");
    let s = session_of(&mut f, "codex", Value::Null, Value::Null);
    change(&mut f, &s, &[("title", text("Other"))]);
    assert!(!f.store().project_started(&s.project_id).unwrap());
    let user = sent(&[("type", text("message.user")), ("text", text("hi"))]);
    f.store().append(&s.id, &user, None).unwrap();
    assert!(f.store().project_started(&s.project_id).unwrap());
}

#[test]
fn an_unknown_session_changes_nothing() {
    let mut f = Layout::new("change-unknown");
    let change = SessionChange::parse("codex", &sent(&[("title", text("x"))])).unwrap();
    assert!(matches!(
        f.store().change_session("0123", &change),
        Err(StoreError::NotFound("Unknown session"))
    ));
}

/// Orchestra 0.1.0's own statement for a new session: it names no columns, so it fails as
/// soon as the table has another one.
#[test]
fn version_0_1_0_can_still_make_sessions_in_the_folder() {
    let mut f = Layout::new("old-version");
    let s = session_of(&mut f, "claude", Value::Null, text("low"));
    f.store()
        .connection()
        .execute(
            "INSERT INTO sessions VALUES (?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                "0abc",
                s.project_id,
                "codex",
                None::<String>,
                "By 0.1.0",
                None::<String>,
                None::<String>,
                "idle",
                1.0,
                1.0,
                "edit",
                None::<String>
            ],
        )
        .unwrap();
    assert_eq!(f.store().session("0abc").unwrap().effort, None);
}

/// A folder of 0.1.0 has no table for the choices: opening adds it and keeps everything.
#[test]
fn a_folder_of_version_0_1_0_opens_with_its_sessions() {
    let mut f = Layout::new("upgrade");
    let s = session_of(&mut f, "claude", text("opus"), Value::Null);
    f.store()
        .connection()
        .execute("DROP TABLE session_choices", [])
        .unwrap();
    f.reopen();
    assert_eq!(f.store().session(&s.id).unwrap(), s);
    change(&mut f, &s, &[("effort", text("high"))]);
    assert_eq!(
        f.store().session(&s.id).unwrap().effort.as_deref(),
        Some("high")
    );
}

#[test]
fn a_folder_of_a_newer_version_is_refused_in_words() {
    let mut f = Layout::new("newer");
    f.store()
        .connection()
        .execute_batch("PRAGMA user_version=7")
        .unwrap();
    f.store.take().unwrap().close().unwrap();
    let err = Store::open(&f.data).unwrap_err();
    assert!(matches!(err, StoreError::Newer(7)), "{err:?}");
    assert!(
        err.to_string().contains("newer version of Orchestra"),
        "{err}"
    );
}
