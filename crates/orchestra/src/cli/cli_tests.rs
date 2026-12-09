//! Tests for the dispatch, help and usage errors, which never touch the current folder.
//! Expected texts were printed by the Go program (`e7498f6`, Go 1.27.2, Windows).
//! The commands themselves are tested by running the binary (`tests/cli.rs`).

use super::*;

struct Outcome {
    code: i32,
    out: String,
    err: String,
}

fn run_args(args: &[&str]) -> Outcome {
    let args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &args,
        &mut Io {
            out: &mut out,
            err: &mut err,
            stop: StopSignal::new(),
            catch_interrupt: false,
        },
    );
    Outcome {
        code,
        out: String::from_utf8(out).unwrap(),
        err: String::from_utf8(err).unwrap(),
    }
}

const USAGE: &str = "\
usage: orchestra {status,claim,release,emit,listen,run,start,init,doctor,serve,ui,chat,version,shortcut,openrouter-key,models} ...

Autonomous Multi-Agent Orchestration & IPC Event Bus (Go binary)

commands:
  status    Show current state and lock information
  claim     Claim writer lock for a task
  release   Release writer lock and request handoff
  emit      Emit a custom event on the bus
  listen    Stream incoming events live
  run       Run a Python script through the orchestra runner
  start     Start the autonomous orchestrator daemon
  init      Create a starter orchestra.json configuration
  doctor    Check which agent CLIs are installed and logged in
  serve     Start the protected local HTTP/WebSocket API (no UI)
  ui        Open the local agent workspace in your browser
  chat      Chat with an agent in a project folder
  version   Print the Orchestra version
  shortcut  Add (or --remove) a Start menu / app launcher entry that opens the workspace
  openrouter-key Save the OpenRouter key in the OS keyring (hidden terminal input)
  models    List OpenRouter models that support tools (public catalog; no key needed)
";

const CLAIM_USAGE: &str =
    "usage: orchestra claim TASK_ID [--agent AGENT] [--scope SCOPE] [--lease LEASE] [--force]\n";

fn usage_error(usage: &str, name: &str, msg: &str) -> String {
    format!("{usage}orchestra {name}: error: {msg}\n")
}

#[test]
fn help_prints_the_usage_on_stdout() {
    for flag in ["-h", "--help"] {
        let r = run_args(&[flag]);
        assert_eq!((r.code, r.out.as_str(), r.err.as_str()), (0, USAGE, ""));
    }
}

/// Go: `TestCLIMessagesAndExitCodes` (`--agent x` is a usage error).
#[test]
fn an_unknown_command_is_a_usage_error() {
    let r = run_args(&["bogus"]);
    assert_eq!(r.code, 2);
    assert_eq!(r.out, "");
    assert_eq!(
        r.err,
        format!("{USAGE}orchestra: error: argument command: invalid choice: 'bogus'\n")
    );
    let r = run_args(&["--agent", "x"]);
    assert_eq!(r.code, 2);
    assert!(r.err.ends_with("invalid choice: '--agent'\n"), "{}", r.err);
    // No abbreviation of command names either.
    assert_eq!(run_args(&["stat"]).code, 2);
}

#[test]
fn command_help_is_found_anywhere_before_a_double_dash() {
    let help = "usage: orchestra claim TASK_ID [--agent AGENT] [--scope SCOPE] [--lease LEASE] [--force]\n\nClaim writer lock for a task\n";
    for args in [
        &["claim", "-h"][..],
        &["claim", "A", "--agent", "x", "--help"],
        &["claim", "--bogus", "-h"],
        // The value of --agent is "-h" for the parser, but help is found first.
        &["claim", "--agent", "-h"],
    ] {
        let r = run_args(args);
        assert_eq!(
            (r.code, r.out.as_str(), r.err.as_str()),
            (0, help, ""),
            "{args:?}"
        );
    }
    // `run` passes its arguments through, but help is still found first (Go's quirk).
    let r = run_args(&["run", "x", "-h"]);
    assert_eq!(r.code, 0);
    assert_eq!(
        r.out,
        "usage: orchestra run SCRIPT [ARGS ...]\n\nRun a Python script through the orchestra runner\n"
    );
    // After `--`, -h is an ordinary argument.
    let r = run_args(&["claim", "A", "--", "-h"]);
    assert_eq!(r.code, 2);
    assert_eq!(r.out, "");
    assert_eq!(
        r.err,
        usage_error(CLAIM_USAGE, "claim", "unrecognized arguments: -h")
    );
}

#[test]
fn usage_errors_match_go() {
    let cases: &[(&[&str], &str, &str)] = &[
        (
            &["claim"],
            CLAIM_USAGE,
            "the following arguments are required: task_id",
        ),
        (
            &["claim", "A", "B", "C"],
            CLAIM_USAGE,
            "unrecognized arguments: B C",
        ),
        (
            &["claim", "--lease"],
            CLAIM_USAGE,
            "argument --lease: expected one argument",
        ),
        (
            &["claim", "A", "--lease", "0x10"],
            CLAIM_USAGE,
            "argument --lease: invalid int value: '0x10'",
        ),
        (
            &["status", "--json=1"],
            "usage: orchestra status [--json]\n",
            "argument --json: ignored explicit argument '1'",
        ),
        (
            &["status", "--sta"],
            "usage: orchestra status [--json]\n",
            "unrecognized arguments: --sta",
        ),
        (
            &["status", "extra"],
            "usage: orchestra status [--json]\n",
            "unrecognized arguments: extra",
        ),
        (
            &["start", "--interval", "0x1p-2", "extra"],
            "usage: orchestra start [--interval INTERVAL]\n",
            "unrecognized arguments: extra",
        ),
        (
            &["start", "--interval", "soon"],
            "usage: orchestra start [--interval INTERVAL]\n",
            "argument --interval: invalid float value: 'soon'",
        ),
        (
            &["release", "--status"],
            "usage: orchestra release [--agent AGENT] [--status {complete,paused,failed}] [--summary SUMMARY] [--force]\n",
            "argument --status: expected one argument",
        ),
        (
            &["run"],
            "usage: orchestra run SCRIPT [ARGS ...]\n",
            "the following arguments are required: script, args",
        ),
        (
            &["run", "--x", "s"],
            "usage: orchestra run SCRIPT [ARGS ...]\n",
            "unrecognized arguments: --x",
        ),
        (
            &["emit"],
            "usage: orchestra emit EVENT_TYPE [PAYLOAD] [--agent AGENT]\n",
            "the following arguments are required: event_type",
        ),
        (
            &["emit", "A", "{}", "C", "D"],
            "usage: orchestra emit EVENT_TYPE [PAYLOAD] [--agent AGENT]\n",
            "unrecognized arguments: C D",
        ),
        (
            &["listen", "extra"],
            "usage: orchestra listen [--all]\n",
            "unrecognized arguments: extra",
        ),
        (
            &["init", "--force=yes"],
            "usage: orchestra init [--force]\n",
            "argument --force: ignored explicit argument 'yes'",
        ),
        (
            &["version", "x"],
            "usage: orchestra version\n",
            "unrecognized arguments: x",
        ),
    ];
    for (args, usage, msg) in cases {
        let r = run_args(args);
        assert_eq!(r.code, 2, "{args:?}");
        assert_eq!(r.out, "", "{args:?}");
        assert_eq!(r.err, usage_error(usage, args[0], msg), "{args:?}");
    }
}

/// Go: `TestVersionCommand`.
#[test]
fn version_command() {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    };
    let r = run_args(&["version"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.starts_with("orchestra "), "{}", r.out);
    assert!(r.out.contains(&format!("{os}/{arch}")), "{}", r.out);
    assert_eq!(r.out, format!("{}\n", commands::version_string()));
    // --version ignores anything after it.
    let r = run_args(&["--version", "extra", "--bogus"]);
    assert_eq!(r.code, 0);
    assert!(r.out.starts_with("orchestra "), "{}", r.out);
}

#[test]
fn commands_not_ported_parse_like_go_then_say_so() {
    let not_yet = |name: &str| {
        format!("orchestra-rs: \"{name}\" is not available yet; use the Go orchestra\n")
    };
    for (args, name) in [
        (&["doctor"][..], "doctor"),
        (&["doctor", "--json"], "doctor"),
        (&["serve", "--data-dir", "x"], "serve"),
        (&["ui", "--browser"], "ui"),
        (&[], "ui"),
        (&["--browser"], "ui"),
        (
            &["chat", "-a", "claude", "hello", "-x", "-abc", "-a=codex"],
            "chat",
        ),
        (
            &[
                "chat",
                "-p",
                "read-only",
                "-C",
                "dir",
                "-m",
                "m",
                "-r",
                "id",
                "--json",
            ],
            "chat",
        ),
        (&["shortcut", "--remove"], "shortcut"),
        (&["openrouter-key"], "openrouter-key"),
        (&["models", "--json"], "models"),
    ] {
        let r = run_args(args);
        assert_eq!(r.code, commands::NOT_PORTED_EXIT, "{args:?}");
        assert_eq!(r.out, "", "{args:?}");
        assert_eq!(r.err, not_yet(name), "{args:?}");
    }
    // Their help and usage errors are Go's.
    let r = run_args(&["doctor", "-h"]);
    assert_eq!(
        (r.code, r.out.as_str()),
        (
            0,
            "usage: orchestra doctor [--json]\n\nCheck which agent CLIs are installed and logged in\n"
        )
    );
    let r = run_args(&["--browser", "-h"]);
    assert_eq!(r.code, 0);
    assert!(
        r.out
            .starts_with("usage: orchestra ui [--data-dir DATA_DIR] [--browser]\n"),
        "{}",
        r.out
    );
    let chat = "usage: orchestra chat [PROMPT ...] [--agent AGENT] [--model MODEL] [--permission {read-only,edit,full}] [--cwd CWD] [--resume RESUME] [--json]\n";
    for (args, usage, msg) in [
        (
            &["chat", "-a"][..],
            chat,
            "argument --agent: expected one argument",
        ),
        (
            &["chat", "-p", "bogus"],
            chat,
            "argument --permission: invalid choice: 'bogus' (choose from 'read-only', 'edit', 'full')",
        ),
        (
            &["ui", "--=x"],
            "usage: orchestra ui [--data-dir DATA_DIR] [--browser]\n",
            "unrecognized arguments: --=x",
        ),
        (
            &["models", "--json", "extra"],
            "usage: orchestra models [--json]\n",
            "unrecognized arguments: extra",
        ),
        (
            &["openrouter-key", "x"],
            "usage: orchestra openrouter-key\n",
            "unrecognized arguments: x",
        ),
        (
            &["shortcut", "--remove=1"],
            "usage: orchestra shortcut [--remove]\n",
            "argument --remove: ignored explicit argument '1'",
        ),
        (
            &["serve", "--data-dir"],
            "usage: orchestra serve [--data-dir DATA_DIR]\n",
            "argument --data-dir: expected one argument",
        ),
    ] {
        let r = run_args(args);
        assert_eq!(r.code, 2, "{args:?}");
        assert_eq!(r.err, usage_error(usage, args[0], msg), "{args:?}");
    }
}

#[cfg(windows)]
#[test]
fn windows_arguments_turn_unpaired_surrogates_into_replacement_characters() {
    use std::os::windows::ffi::OsStringExt as _;
    let arg = OsString::from_wide(&[u16::from(b'a'), 0xDC00, 0xD800, 0xD83C, 0xDF89, 0xDFFF]);
    let text = text_args([arg, OsString::from("é")]).unwrap();
    assert_eq!(text, ["a\u{FFFD}\u{FFFD}\u{1F389}\u{FFFD}", "é"]);
}

#[cfg(unix)]
#[test]
fn unix_arguments_that_are_not_utf8_are_refused() {
    use std::os::unix::ffi::OsStringExt as _;
    let args = [
        OsString::from("claim"),
        OsString::from_vec(vec![b'a', 0xFF]),
    ];
    let err = text_args(args).unwrap_err();
    assert_eq!(err, NotUnicode { position: 2 });
    assert_eq!(text_args([OsString::from("é")]).unwrap(), ["é"]);
}
