//! Go: `internal/players/mappers_test.go`, on the same recordings
//! (`tests/data/agents`).

use super::mapper::kinds;
use super::*;
use crate::gojson;

pub(crate) const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/agents");

pub(crate) fn project() -> &'static str {
    if cfg!(windows) {
        r"C:\project"
    } else {
        "/project"
    }
}

/// Go's `localizeFixture`: the recorded `C:\project` becomes `/project` off Windows.
pub(crate) fn localize(line: &str) -> String {
    if cfg!(windows) {
        return line.to_owned();
    }
    let pairs = [
        (r"C:\\project\\", "/project/"),
        ("C:/project/", "/project/"),
        (r"C:\\project", "/project"),
        ("C:/project", "/project"),
    ];
    let mut out = String::new();
    let mut rest = line;
    'outer: while let Some(c) = rest.chars().next() {
        for (old, new) in pairs {
            if let Some(after) = rest.strip_prefix(old) {
                out.push_str(new);
                rest = after;
                continue 'outer;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

pub(crate) fn fixture_lines(name: &str) -> Vec<Map> {
    let path = format!("{FIXTURES}/{name}");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{path}: {err}"));
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| {
            gojson::decode(localize(l).as_bytes())
                .ok()
                .and_then(gojson::Value::into_object)
                .unwrap_or_else(|| panic!("{name}: not an object: {l}"))
        })
        .collect()
}

fn replay(m: &mut dyn Mapper, name: &str) -> Vec<Event> {
    fixture_lines(name).iter().flat_map(|o| m.feed(o)).collect()
}

pub(crate) fn of_type<'a>(events: &'a [Event], kind: &str) -> Vec<&'a Event> {
    events.iter().filter(|e| e.kind == kind).collect()
}

pub(crate) fn count(events: &[Event], kind: &str) -> usize {
    of_type(events, kind).len()
}

pub(crate) fn text_of(events: &[Event]) -> String {
    of_type(events, TEXT_DELTA)
        .iter()
        .map(|e| e.str("text"))
        .collect()
}

fn input(e: &Event) -> Map {
    match e.data.get("input") {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    }
}

fn obj(text: &str) -> Map {
    gojson::decode(text.as_bytes())
        .ok()
        .and_then(Value::into_object)
        .unwrap_or_else(|| panic!("not an object: {text}"))
}

fn num(e: &Event, key: &str) -> f64 {
    match e.data.get(key) {
        Some(Value::Number(n)) => *n,
        other => panic!("{key} = {other:?}"),
    }
}

fn last(ev: &[Event]) -> &Event {
    ev.last().unwrap_or_else(|| panic!("no events"))
}

// ------------------------------------------------------------------ codex

#[test]
fn codex_edit_turn() {
    let mut m = CodexMapper::new(project());
    let ev = replay(&mut m, "codex_edit.jsonl");
    assert_eq!(m.session_id(), "01a1d9a8-e58b-7e22-8a89-cbe634014e35");
    assert_eq!(ev[0].kind, SESSION_STARTED);
    assert_eq!(kinds(&ev)[ev.len() - 2..], [USAGE, TURN_COMPLETED]);
    let text = text_of(&ev);
    assert!(
        text.contains("goodbye") && text.contains("\n\n"),
        "{text:?}"
    );
    let shell = of_type(&ev, TOOL_STARTED)
        .into_iter()
        .find(|e| e.str("name") == "shell")
        .unwrap_or_else(|| panic!("no shell"));
    assert_eq!(
        input(shell).get("command"),
        Some(&Value::String("cat a.txt".into()))
    );
    let raw = match input(shell).get("raw_command") {
        Some(Value::String(s)) => s.to_lowercase(),
        other => panic!("{other:?}"),
    };
    assert!(raw.contains("powershell"));
    assert_eq!(of_type(&ev, TOOL_OUTPUT)[0].str("chunk").trim(), "hello");
    let changed = of_type(&ev, FILE_CHANGED);
    assert_eq!(changed.len(), 1);
    assert_eq!(
        (changed[0].str("path"), changed[0].str("kind")),
        ("a.txt", "update")
    );
    for e in of_type(&ev, TOOL_FINISHED) {
        assert_eq!(e.data.get("ok"), Some(&Value::Bool(true)), "{e:?}");
    }
    assert!((num(of_type(&ev, USAGE)[0], "output_tokens") - 167.0).abs() < f64::EPSILON);
}

#[test]
fn display_command_unwraps_shells() {
    let ps = r#""C:\\WINDOWS\\System32\\WindowsPowerShell\\v1.0\\powershell.exe" -Command "#;
    let cases = [
        (format!("{ps}'cat a.txt'"), "cat a.txt"),
        (format!("{ps}'echo ''hi'''"), "echo 'hi'"),
        (
            format!(r#"{ps}"python -c \"print(1)\"""#),
            r#"python -c "print(1)""#,
        ),
        ("/bin/bash -lc 'ls -la'".to_owned(), "ls -la"),
        ("git status".to_owned(), "git status"),
    ];
    for (input, want) in cases {
        assert_eq!(display_command(&input), want, "{input}");
    }
}

#[test]
fn codex_resume_turn() {
    let ev = replay(&mut CodexMapper::new(project()), "codex_resume.jsonl");
    assert_eq!(text_of(&ev), "goodbye");
}

#[test]
fn codex_error_turn_reports_once_and_keeps_warning_as_notice() {
    let mut m = CodexMapper::new(project());
    let mut ev = replay(&mut m, "codex_error.jsonl");
    ev.extend(m.finish(1, ""));
    assert_eq!(count(&ev, ERROR), 1);
    assert!(
        of_type(&ev, ERROR)[0]
            .str("message")
            .contains("not supported")
    );
    assert_eq!((count(&ev, NOTICE), count(&ev, TURN_COMPLETED)), (1, 1));
    assert_eq!(last(&ev).str("stop_reason"), "error");
}

// ------------------------------------------------------------------ claude

#[test]
fn claude_tool_turn() {
    let mut m = ClaudeMapper::new(project());
    let ev = replay(&mut m, "claude_tool.jsonl");
    assert_eq!(m.session_id(), "779a99ae-8bc5-428c-9bcb-6c0c54f66d21");
    assert_eq!(
        ev[0].data.get("model"),
        Some(&Value::String("claude-opus-5-5".into()))
    );
    let (started, finished) = (
        of_type(&ev, TOOL_STARTED)[0],
        of_type(&ev, TOOL_FINISHED)[0],
    );
    assert_eq!(started.data.get("id"), finished.data.get("id"));
    assert_eq!(finished.data.get("ok"), Some(&Value::Bool(true)));
    assert!(text_of(&ev).contains("goodbye") && last(&ev).kind == TURN_COMPLETED);
}

fn sep_join(parts: &[&str]) -> String {
    parts.join(std::path::MAIN_SEPARATOR_STR)
}

#[test]
fn claude_edit_tool_reports_changed_file() {
    let mut m = ClaudeMapper::new(project());
    let file = sep_join(&[project(), "src", "x.py"]);
    let mut use_block = Map::new();
    use_block.insert("file_path".into(), Value::String(file));
    let block = Value::Object(data([
        ("type", text("tool_use")),
        ("id", text("t1")),
        ("name", text("Edit")),
        ("input", Value::Object(use_block)),
    ]));
    let msg = data([
        ("type", text("assistant")),
        (
            "message",
            Value::Object(data([("content", Value::Array(vec![block]))])),
        ),
    ]);
    let mut ev = m.feed(&msg);
    ev.extend(m.feed(&obj(
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok","is_error":false}]}}"#,
    )));
    let changed = of_type(&ev, FILE_CHANGED);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].str("path"), sep_join(&["src", "x.py"]));
    assert_eq!(changed[0].str("kind"), "update");
}

#[test]
fn claude_write_that_creates_a_file_is_an_add() {
    let mut m = ClaudeMapper::new(project());
    let target = sep_join(&[project(), "test_calc.py"]);
    let block = Value::Object(data([
        ("type", text("tool_use")),
        ("id", text("w1")),
        ("name", text("Write")),
        ("input", Value::Object(data([("file_path", text(&target))]))),
    ]));
    m.feed(&data([
        ("type", text("assistant")),
        (
            "message",
            Value::Object(data([("content", Value::Array(vec![block]))])),
        ),
    ]));
    let result = Value::Object(data([
        ("type", text("tool_result")),
        ("tool_use_id", text("w1")),
        ("is_error", Value::Bool(false)),
        (
            "content",
            text(format!("File created successfully at: {target}")),
        ),
    ]));
    let ev = m.feed(&data([
        ("type", text("user")),
        (
            "message",
            Value::Object(data([("content", Value::Array(vec![result]))])),
        ),
    ]));
    let changed = of_type(&ev, FILE_CHANGED);
    assert_eq!(changed.len(), 1);
    assert_eq!(
        (changed[0].str("path"), changed[0].str("kind")),
        ("test_calc.py", "add")
    );
}

#[test]
fn claude_error_result() {
    let ev = ClaudeMapper::new(project()).feed(&obj(
        r#"{"type":"result","is_error":true,"result":"Invalid API key","usage":{}}"#,
    ));
    assert_eq!(kinds(&ev), [USAGE, ERROR, TURN_COMPLETED]);
}

// ------------------------------------------------------------------ antigravity

#[test]
fn antigravity_reply_keeps_the_done_tail() {
    let mut m = AntigravityMapper::new(project());
    let ev = replay(&mut m, "agy_pong.jsonl");
    assert_eq!(m.session_id(), "027c9fb3-dc8a-458e-b380-bc6e642e094d");
    assert_eq!(ev[0].kind, SESSION_STARTED);
    assert_eq!(text_of(&ev), "pong\n");
    assert!((num(of_type(&ev, USAGE)[0], "output_tokens") - 3134.0).abs() < f64::EPSILON);
    assert_eq!(last(&ev).str("stop_reason"), "end_turn");
    assert_eq!(count(&ev, TURN_COMPLETED), 1);
}

#[test]
fn antigravity_command_and_edit_turn() {
    let mut m = AntigravityMapper::new(project());
    let ev = replay(&mut m, "agy_edit.jsonl");
    let started = of_type(&ev, TOOL_STARTED);
    assert_eq!(started.len(), 2);
    assert_eq!(
        (started[0].str("name"), started[1].str("name")),
        ("run_command", "edit_file")
    );
    assert_eq!(
        input(started[0]).get("CommandLine"),
        Some(&Value::String("type a.txt".into()))
    );
    assert!(of_type(&ev, TOOL_OUTPUT)[0].str("chunk").contains("hello"));
    for e in of_type(&ev, TOOL_FINISHED) {
        assert_eq!(e.data.get("ok"), Some(&Value::Bool(true)));
    }
    let changed = of_type(&ev, FILE_CHANGED);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].str("path"), "a.txt");
    let lines = fixture_lines("agy_edit.jsonl");
    let want = lines
        .last()
        .map(|l| jsonvalues::str_of(jsonvalues::map_of(l, "result"), "response", ""))
        .unwrap_or_default();
    assert_eq!(localize(&text_of(&ev)), want);
    let usage = of_type(&ev, USAGE)[0];
    assert!((num(usage, "input_tokens") - f64::from(21_827 + 29_735)).abs() < f64::EPSILON);
    assert!((num(usage, "cached_input_tokens") - 29_735.0).abs() < f64::EPSILON);
}

#[test]
fn antigravity_denied_command_is_explained_not_silent() {
    let ev = replay(&mut AntigravityMapper::new(project()), "agy_denied.jsonl");
    let finished = of_type(&ev, TOOL_FINISHED);
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0].data.get("ok"), Some(&Value::Bool(false)));
    assert!(of_type(&ev, TOOL_OUTPUT)[0].str("chunk").contains("denied"));
    let notices: Vec<&str> = of_type(&ev, NOTICE)
        .iter()
        .map(|e| e.str("message"))
        .collect();
    assert!(notices.contains(&"Permission denied: Bash"), "{notices:?}");
    assert!(
        notices.iter().any(|n| n.contains("--permission edit")),
        "{notices:?}"
    );
    assert_eq!(text_of(&ev), "");
    assert_eq!(last(&ev).str("stop_reason"), "end_turn");
}

#[test]
fn antigravity_error_envelope() {
    let mut m = AntigravityMapper::new(project());
    let ev = m.feed(&obj(
        r#"{"event":"result","result":{"conversation_id":"","status":"ERROR","error":"invalid model selection"}}"#,
    ));
    assert_eq!(m.session_id(), "");
    assert_eq!(kinds(&ev), [USAGE, ERROR, TURN_COMPLETED]);
}

#[test]
fn antigravity_cancelled_envelope() {
    let ev = AntigravityMapper::new(project())
        .feed(&obj(r#"{"event":"result","result":{"status":"CANCELED"}}"#));
    assert_eq!(last(&ev).str("stop_reason"), "cancelled");
}

#[test]
fn antigravity_write_file_reports_a_changed_file() {
    let mut m = AntigravityMapper::new(project());
    let target = sep_join(&[project(), "test_calc.py"]);
    let step = |state: &str| {
        data([
            ("event", text("step_update")),
            (
                "step_update",
                Value::Object(data([
                    ("step_index", Value::Number(3.0)),
                    ("step_type", text("tool")),
                    ("tool_name", text("write_file")),
                    ("state", text(state)),
                    (
                        "tool_info",
                        Value::Object(data([
                            ("name", text("write_file")),
                            ("parameters", Value::Object(data([("Path", text(&target))]))),
                        ])),
                    ),
                ])),
            ),
        ])
    };
    let mut ev = m.feed(&step("ACTIVE"));
    ev.extend(m.feed(&step("DONE")));
    let changed = of_type(&ev, FILE_CHANGED);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].str("path"), "test_calc.py");
}

// ------------------------------------------------------------------ commands

fn arg_after<'a>(argv: &'a [String], flag: &str) -> &'a str {
    argv.iter()
        .position(|a| a == flag)
        .and_then(|i| argv.get(i + 1))
        .map_or("", String::as_str)
}

#[test]
fn codex_new_and_resume_commands() {
    let mut opts = Options {
        cwd: project().into(),
        model: "gpt-5".into(),
        permission: "read-only".into(),
        ..Options::default()
    };
    let (argv, stdin) = CodexBackend.build_command("fix & test", &opts);
    assert_eq!(stdin.as_deref(), Some("fix & test"));
    assert!(!argv.iter().any(|a| a == "fix & test"));
    assert!(
        argv.iter().any(|a| a == "--skip-git-repo-check"),
        "{argv:?}"
    );
    assert_eq!(
        (arg_after(&argv, "-s"), arg_after(&argv, "-m")),
        ("read-only", "gpt-5")
    );
    "abc".clone_into(&mut opts.session_id);
    let (argv, _) = CodexBackend.build_command("again", &opts);
    assert_eq!(argv[..3], ["codex", "exec", "resume"]);
    assert!(argv.iter().any(|a| a == "sandbox_mode=read-only"));
    assert!(
        argv.iter().any(|a| a == "--skip-git-repo-check"),
        "{argv:?}"
    );
    assert_eq!(argv[argv.len() - 2..], ["abc", "-"]);
    assert!(!argv.iter().any(|a| a == "-s"));
}

#[test]
fn claude_and_antigravity_permissions() {
    // edit = auto: acceptEdits refuses every shell command headlessly.
    for (perm, mode) in [
        ("read-only", "plan"),
        ("edit", "auto"),
        ("full", "bypassPermissions"),
    ] {
        let opts = Options {
            cwd: project().into(),
            permission: perm.into(),
            ..Options::default()
        };
        let (argv, _) = ClaudeBackend.build_command("x", &opts);
        assert_eq!(arg_after(&argv, "--permission-mode"), mode, "{perm}");
    }
    let opts = Options {
        cwd: project().into(),
        permission: "read-only".into(),
        session_id: "c1".into(),
        ..Options::default()
    };
    let (argv, stdin) = AntigravityBackend.build_command("-x & hi", &opts);
    assert!(
        !argv.iter().any(|a| a == "-x & hi"),
        "prompt never on the command line"
    );
    assert_eq!(
        stdin.as_deref(),
        Some("{\"event\": \"user\", \"message\": {\"content\": \"-x & hi\"}}\n")
    );
    assert_eq!(arg_after(&argv, "--input-format"), "stream-json");
    assert_eq!(
        (
            arg_after(&argv, "--mode"),
            arg_after(&argv, "--conversation")
        ),
        ("plan", "c1")
    );
    let has = |argv: &[String], a: &str| argv.iter().any(|x| x == a);
    let edit = AntigravityBackend
        .build_command(
            "hi",
            &Options {
                cwd: project().into(),
                permission: "edit".into(),
                ..Options::default()
            },
        )
        .0;
    assert!(
        has(&edit, "--sandbox")
            && !has(&edit, "--mode")
            && !has(&edit, "--dangerously-skip-permissions")
    );
    let full = AntigravityBackend
        .build_command(
            "hi",
            &Options {
                cwd: project().into(),
                permission: "full".into(),
                ..Options::default()
            },
        )
        .0;
    assert!(has(&full, "--dangerously-skip-permissions"));
}

/// A resumed conversation gets what the session has now: the new model, effort and access.
#[test]
fn resumed_commands_carry_the_model_the_effort_and_the_access() {
    let opts = |model: &str, effort: &str, perm: &str| Options {
        cwd: project().into(),
        model: model.into(),
        effort: effort.into(),
        permission: perm.into(),
        session_id: "c1".into(),
        ..Options::default()
    };
    let (claude, _) = ClaudeBackend.build_command("x", &opts("sonnet", "low", "read-only"));
    assert_eq!(
        claude[5..],
        [
            "--permission-mode",
            "plan",
            "--model",
            "sonnet",
            "--effort",
            "low",
            "--resume",
            "c1"
        ]
    );
    let (agy, _) = AntigravityBackend.build_command("x", &opts("m", "xhigh", "read-only"));
    assert_eq!(
        agy[5..],
        [
            "--mode",
            "plan",
            "--model",
            "m",
            "--effort",
            "xhigh",
            "--conversation",
            "c1"
        ]
    );
    let (codex, _) = CodexBackend.build_command("x", &opts("m", "ultra", "read-only"));
    let joined = codex.join(" ");
    assert!(
        joined.contains("-m m -c model_reasoning_effort=ultra -c sandbox_mode=read-only c1 -"),
        "{joined}"
    );
    // Images take the same way.
    let image = ClaudeBackend.build_image_command("x", &[], &opts("sonnet", "low", "read-only"));
    assert!(image.is_ok_and(|(argv, _)| argv[..claude.len()] == claude[..]));
}

/// None chosen: nothing is passed, so the agent's own settings count.
#[test]
fn no_effort_means_no_flag() {
    let opts = Options {
        cwd: project().into(),
        ..Options::default()
    };
    for argv in [
        ClaudeBackend.build_command("x", &opts).0,
        AntigravityBackend.build_command("x", &opts).0,
        CodexBackend.build_command("x", &opts).0,
    ] {
        let joined = argv.join(" ");
        assert!(
            !joined.contains("effort") && !joined.contains("model"),
            "{joined}"
        );
    }
}

/// `--resume` without a model keeps the conversation's last one, so going back to the
/// default has to be said, and only then: a conversation that never had another model may run
/// on the one from the user's own settings.
#[test]
fn claude_goes_back_to_the_default_model_only_when_asked() {
    let model = |session: &str, reset: bool| {
        let opts = Options {
            cwd: project().into(),
            session_id: session.into(),
            model_reset: reset,
            ..Options::default()
        };
        let (argv, _) = ClaudeBackend.build_command("x", &opts);
        arg_after(&argv, "--model").to_owned()
    };
    assert_eq!(model("c1", true), "default");
    assert_eq!(model("c1", false), "");
    assert_eq!(model("", true), "", "a new conversation has no other model");
}

#[test]
fn bad_permission_rejected() {
    let bad = Options {
        cwd: project().into(),
        permission: "yolo".into(),
        ..Options::default()
    };
    let err = new_codex(bad).map(|_| ()).err();
    assert_eq!(
        err.map(|e| e.to_string()).as_deref(),
        Some("permission must be one of [read-only edit full]")
    );
    let p = new_claude(Options {
        cwd: project().into(),
        ..Options::default()
    })
    .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!((p.opts().permission.as_str(), p.id()), ("edit", CLAUDE_ID));
}
