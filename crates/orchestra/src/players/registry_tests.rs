//! Go: `internal/registry/registry_test.go`.

use super::super::tests::TempDir;
use super::*;

#[test]
fn players_in_python_order() {
    assert_eq!(ids()[..3], ["codex", "antigravity", "claude"]);
    let spec = get("claude").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(spec.login_hint, "claude  (then /login)");
    assert_eq!(
        spec.login_check,
        Some(vec!["claude".into(), "auth".into(), "status".into()])
    );
    let agy = get("antigravity").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(agy.login_check, None, "agy has no login check");
    let dir = TempDir::new("registry");
    let opts = |permission: &str| Options {
        cwd: dir.path(),
        permission: permission.into(),
        ..Options::default()
    };
    let p = (spec.new)(opts("read-only")).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(p.id(), "claude");
    assert!((spec.new)(opts("yolo")).is_err(), "bad permission accepted");
}

#[test]
fn get_unknown() {
    let err = get("nope")
        .map(|_| ())
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(
        err.starts_with("Unknown player 'nope'. Known: codex, antigravity, claude"),
        "{err}"
    );
}

fn result(exit_code: i64, stdout: &str, stderr: &str) -> RunResult {
    RunResult {
        exit_code,
        stdout: stdout.into(),
        stderr: stderr.into(),
        ..RunResult::default()
    }
}

#[test]
fn logged_in_parses_claude_json() {
    let cases = [
        (
            result(0, r#"{"loggedIn": true, "authMethod": "claude.ai"}"#, ""),
            true,
        ),
        (result(0, "{\"loggedIn\": false}\n", ""), false),
        (result(0, "Logged in using ChatGPT", ""), true),
        (result(0, "Not logged in", ""), false),
        (result(0, "", "You are not logged in."), false),
        (result(1, r#"{"loggedIn": true}"#, ""), false),
        (result(-1, "", "Command timed out after 30 seconds."), false),
        (result(0, r#"{"other": 1}"#, ""), true),
    ];
    for (res, want) in cases {
        assert_eq!(logged_in(&res), want, "{res:?}");
    }
}

#[test]
fn ready() {
    let path = |logged_in| Health {
        path: "x".into(),
        logged_in,
        ..Health::default()
    };
    assert!(!Health::default().ready() && path(None).ready());
    assert!(!path(Some(false)).ready() && path(Some(true)).ready());
    let m = Health {
        id: "codex".into(),
        name: "Codex".into(),
        ..Health::default()
    }
    .to_map();
    assert_eq!(m.get("path"), Some(&Value::Null));
    assert_eq!(m.get("logged_in"), Some(&Value::Null));
    assert_eq!(m.get("ready"), Some(&Value::Bool(false)));
    assert_eq!(m.get("id"), Some(&Value::String("codex".into())));
}

fn fake_spec(executable: &str, login_check: Option<Vec<String>>) -> Spec {
    Spec {
        id: "fake".into(),
        display_name: "Fake".into(),
        executable: executable.into(),
        install_hint: "install".into(),
        login_hint: "fakeclaude login".into(),
        login_check,
        new: boxed_claude,
        health: None,
    }
}

#[test]
fn check_not_installed() {
    let mut spec = fake_spec(
        "definitely-not-a-real-cli-xyz",
        Some(vec!["x".into(), "status".into()]),
    );
    "install x".clone_into(&mut spec.install_hint);
    let h = check(&spec);
    assert!(
        h.path.is_empty() && h.logged_in.is_none() && h.fix == "install x" && !h.ready(),
        "{h:?}"
    );
}

#[test]
fn check_health_override() {
    let mut spec = fake_spec("", None);
    spec.id = "openrouter".into();
    spec.health = Some(|| Health {
        id: "openrouter".into(),
        path: "https://x".into(),
        logged_in: Some(true),
        ..Health::default()
    });
    let h = check(&spec);
    assert!(h.ready() && h.id == "openrouter", "{h:?}");
}

/// The checks run at the same time, so a slow agent doesn't hold up the others, and the
/// results keep the players' order, whichever ends first.
#[test]
fn checks_run_together_and_keep_their_order() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static STARTED: AtomicUsize = AtomicUsize::new(0);
    /// Ready if all three checks were under way at once.
    fn meet(id: &str, pause: u64) -> Health {
        STARTED.fetch_add(1, Ordering::SeqCst);
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while STARTED.load(Ordering::SeqCst) < 3 && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
        std::thread::sleep(Duration::from_millis(pause));
        Health {
            id: id.into(),
            path: "x".into(),
            logged_in: Some(STARTED.load(Ordering::SeqCst) == 3),
            ..Health::default()
        }
    }
    let checks: [fn() -> Health; 3] = [
        || meet("slowest", 60),
        || meet("slower", 30),
        || meet("fast", 0),
    ];
    let begun = std::time::Instant::now();
    let found = check_each(&checks.map(|health| Spec {
        health: Some(health),
        ..fake_spec("", None)
    }));
    let ids: Vec<&str> = found.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids, ["slowest", "slower", "fast"]);
    assert!(
        begun.elapsed() < Duration::from_secs(5),
        "one after another"
    );
    assert!(found.iter().all(Health::ready), "{found:?}");
}

/// Writes an executable that prints a version for `--version` and `login_output` for
/// anything else (Go: `writeFakeCLI`). Go puts it on a `PATH` of its own; Rust tests
/// can't change the environment safely, so the spec names its full path instead, which
/// `resolve` checks as given.
fn write_fake_cli(dir: &TempDir, name: &str, login_output: &str) -> String {
    if cfg!(windows) {
        let script = format!(
            "@echo off\r\nif \"%1\"==\"--version\" (\r\n  echo fake 1.2.3\r\n  exit /b 0\r\n)\r\necho {login_output}\r\nexit /b 0\r\n"
        );
        let path = dir.0.join(format!("{name}.cmd"));
        std::fs::write(&path, script).unwrap_or_else(|err| panic!("{err}"));
        return path.to_string_lossy().into_owned();
    }
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'fake 1.2.3'; exit 0; fi\necho '{login_output}'\n"
    );
    let path = dir.0.join(name);
    std::fs::write(&path, script).unwrap_or_else(|err| panic!("{err}"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
    }
    path.to_string_lossy().into_owned()
}

/// [`check`], tried once more when the program could not be run at all. On Linux a
/// script that was just written can fail to start with `ETXTBSY` while another test's
/// child still holds a copy of its write handle (a fork between write and close).
fn check_fresh_script(spec: &Spec) -> Health {
    let h = check(spec);
    if cfg!(target_os = "linux") && h.version.is_empty() {
        std::thread::sleep(std::time::Duration::from_millis(200));
        return check(spec);
    }
    h
}

#[test]
fn check_with_fake_cli() {
    let login = || Some(vec!["fakeclaude".into(), "auth".into(), "status".into()]);
    let out = TempDir::new("fakecli-out");
    let exe = write_fake_cli(
        &out,
        "fakeclaude",
        r#"{"loggedIn": false, "authMethod": "none"}"#,
    );
    let h = check_fresh_script(&fake_spec(&exe, login()));
    assert!(
        !h.path.is_empty() && h.version == "fake 1.2.3",
        "logged out: {h:?}"
    );
    assert!(
        h.logged_in == Some(false) && h.fix == "fakeclaude login" && !h.ready(),
        "logged out: {h:?}"
    );

    let inside = TempDir::new("fakecli-in");
    let exe = write_fake_cli(&inside, "fakeclaude", r#"{"loggedIn": true}"#);
    let h = check_fresh_script(&fake_spec(&exe, login()));
    assert!(
        h.logged_in == Some(true) && h.fix.is_empty() && h.ready(),
        "logged in: {h:?}"
    );

    // Like agy: installed, login not checkable.
    let h = check_fresh_script(&fake_spec(&exe, None));
    assert!(h.logged_in.is_none() && h.ready(), "no login check: {h:?}");
}

/// The runner adds a cleanup note to stderr; it must never be shown as a version.
#[test]
fn version_line_ignores_the_cleanup_note() {
    let unconfirmed = Some(crate::runner::Unconfirmed::plain());
    let res = RunResult {
        cleanup: unconfirmed.clone(),
        ..result(0, "", "[cleanup] could not confirm")
    };
    assert_eq!(version_line(&res), "");
    let res = RunResult {
        cleanup: unconfirmed,
        ..result(0, "codex-cli 1.2.3\n", "[cleanup] x")
    };
    assert_eq!(version_line(&res), "codex-cli 1.2.3");
    assert_eq!(version_line(&result(0, "", "tool 2.0\n")), "tool 2.0");
}

#[test]
fn health_reaches_the_app_in_its_form() {
    let h = Health {
        id: "claude".into(),
        name: "Claude Code".into(),
        path: "/x/claude".into(),
        logged_in: Some(false),
        fix: "claude  (then /login)".into(),
        ..Health::default()
    };
    let app = h.to_app();
    assert_eq!(
        (app.path.as_deref(), app.version.as_deref()),
        (Some("/x/claude"), None)
    );
    assert_eq!(
        (app.logged_in, app.fix.as_deref()),
        (Some(false), Some("claude  (then /login)"))
    );
}

/// The next turn gets what the session has now.
#[test]
fn a_changed_session_changes_the_next_turns_options() {
    let mut session = Session {
        id: "a1".into(),
        project_id: "p1".into(),
        player: "claude".into(),
        model: Some("opus".into()),
        title: "t".into(),
        worktree: None,
        backend_session_id: Some("c1".into()),
        status: "idle".into(),
        created: 1.0,
        updated: 1.0,
        permission: "full".into(),
        base_commit: None,
        effort: Some("max".into()),
        model_changed: true,
        effort_changed: true,
        archived: false,
    };
    let now = options_for_session(&session, "/x");
    assert_eq!(
        (
            now.model.as_str(),
            now.effort.as_str(),
            now.permission.as_str()
        ),
        ("opus", "max", "full")
    );
    assert_eq!(now.session_id, "c1");
    assert!(!now.model_reset && !now.effort_reset, "one is chosen");
    session.model = None;
    session.effort = None;
    "read-only".clone_into(&mut session.permission);
    let now = options_for_session(&session, "/x");
    assert!(now.model.is_empty() && now.effort.is_empty());
    assert_eq!(now.permission, "read-only");
    assert!(now.model_reset && now.effort_reset);
    session.model_changed = false;
    session.effort_changed = false;
    let now = options_for_session(&session, "/x");
    assert!(!now.model_reset && !now.effort_reset, "never changed");
    // OpenRouter's conversation is saved by Orchestra itself.
    session.player = "openrouter".into();
    assert_eq!(options_for_session(&session, "/x").session_id, "");
}
