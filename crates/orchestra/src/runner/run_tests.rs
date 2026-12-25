//! Each test names the Go test in `internal/runner` (`runner_test.go`, `leftover_test.go`)
//! it matches. Extra tests check values printed by Go 1.27.2 on Windows.

use super::super::test_support::{
    TempDir, assert_never_written, assert_within, env, helper, quoted, serial,
};
use super::*;
use crate::gojson::{self, Value};
use std::time::{Duration, Instant};

fn helper_run(mode: &str, opts: Options) -> RunResult {
    let opts = Options {
        env: env(mode, None),
        ..opts
    };
    Runner::new("").run(
        &Command::args([helper(), "-test.run=NONE".to_owned()]),
        &opts,
    )
}

/// Go: `TestShellStringCommand`.
#[test]
fn shell_string_command() {
    let _serial = serial();
    let temp = TempDir::new();
    let res = Runner::new(&temp.text()).run(&Command::shell("echo hello"), &Options::default());
    assert!(
        res.success && res.exit_code == 0 && res.stdout.contains("hello"),
        "{res:?}"
    );
    assert_eq!(res.command, "echo hello");
}

/// Go: `TestShellStringWithSeveralQuotedParts`. Pipeline commands look like
/// `"C:\...\python.exe" -c "..."`; `cmd /c "<cmd>"` must keep both quoted parts.
#[test]
fn shell_string_with_several_quoted_parts() {
    let _serial = serial();
    let command = format!("{} \"-test.run=NONE\"", quoted(&helper()));
    let opts = Options {
        env: env("exit3", None),
        ..Options::default()
    };
    let res = Runner::new("").run(&Command::shell(&command), &opts);
    assert_eq!(
        res.exit_code, 3,
        "quoted shell command did not run the helper: {res:?}"
    );
}

/// Go: `TestArgsCommandExitCodeAndStderr`.
#[test]
fn args_command_exit_code_and_stderr() {
    let _serial = serial();
    let res = helper_run("exit3", Options::default());
    assert!(
        !res.success && res.exit_code == 3 && res.stderr == "bad",
        "{res:?}"
    );
}

/// Go: `TestParsedJSONTakesLastObjectLine`.
#[test]
fn parsed_json_takes_last_object_line() {
    let _serial = serial();
    let res = helper_run("json", Options::default());
    let parsed = res.parsed_json.clone().unwrap_or_default();
    assert_eq!(parsed.get("tests"), Some(&Value::Number(3.0)), "{res:?}");
    assert_eq!(parsed.get("ok"), Some(&Value::Bool(true)), "{res:?}");
    let whole = extract_json("  {\"whole\": [1, 2]}  ").unwrap();
    assert!(whole.contains_key("whole"), "{whole:?}");
    assert_eq!(extract_json("[1, 2]"), None);
    assert_eq!(extract_json(""), None);
}

/// Extra: what Go's `ExtractJSON` returns for lines that are almost objects.
#[test]
fn extract_json_matches_go_on_odd_input() {
    // CRLF lines, a later line that isn't valid JSON, and an object in the middle.
    let obj = extract_json("x\r\n{\"a\": 1}\r\n{bad}\r\n").unwrap();
    assert_eq!(obj.get("a"), Some(&Value::Number(1.0)));
    // A number too large for float64 fails in Go's Unmarshal, so the line is skipped.
    let obj = extract_json("{\"b\": 2}\n{\"a\": 1e400}").unwrap();
    assert_eq!(obj.get("b"), Some(&Value::Number(2.0)));
    // The last object line wins.
    let obj = extract_json("{\"x\": 1}\n{\"y\": 2}").unwrap();
    assert!(obj.contains_key("y"), "{obj:?}");
    // The last key wins, as in Go.
    let obj = extract_json("{\"a\": 1, \"a\": 2}").unwrap();
    assert_eq!(obj.get("a"), Some(&Value::Number(2.0)));
    // Lines are trimmed before the brace check.
    assert!(extract_json("noise\n   {\"t\": true}\t").is_some());
    assert_eq!(extract_json("noise\n{\"t\": true} x"), None);
    assert_eq!(extract_json("\"text\""), None);
}

/// Go: `TestTimeoutResult`.
#[test]
fn timeout_result() {
    let _serial = serial();
    let start = Instant::now();
    let res = helper_run(
        "sleep",
        Options {
            timeout: Duration::from_secs(1),
            ..Options::default()
        },
    );
    assert!(
        !res.success && res.exit_code == -1 && res.stderr == "Command timed out after 1 seconds.",
        "{res:?}"
    );
    assert_within(start, Duration::from_secs(6), "timeout");
    assert!(
        (1.0..=6.0).contains(&res.duration_seconds),
        "duration {}",
        res.duration_seconds
    );
}

/// Go: `TestACancelledCommandIsStopped`.
#[test]
fn a_cancelled_command_is_stopped() {
    let _serial = serial();
    let opts = Options::default();
    let stop = opts.stop.clone();
    let stopper = std::thread::spawn({
        let stop = stop.clone();
        move || {
            std::thread::sleep(Duration::from_millis(200));
            stop.stop();
        }
    });
    let start = Instant::now();
    let res = helper_run("sleep", opts);
    stopper.join().unwrap();
    assert!(
        !res.success && res.exit_code == -1 && res.stderr == "Command was stopped.",
        "{res:?}"
    );
    assert_eq!(res.cleanup, None);
    assert_within(start, Duration::from_secs(6), "stopping");
    let opts = Options {
        stop,
        ..Options::default()
    };
    let res = helper_run("sleep", opts);
    assert_eq!(
        (res.exit_code, res.stderr.as_str()),
        (-1, "context canceled")
    );
}

/// Extra: `formatSeconds`, as Go prints it.
#[test]
fn seconds_are_formatted_like_go() {
    for (d, want) in [
        (Duration::from_secs(1), "1"),
        (Duration::from_millis(200), "0.2"),
        (Duration::from_millis(1500), "1.5"),
        (Duration::from_nanos(1), "0.000000001"),
        (Duration::from_secs(300), "300"),
    ] {
        assert_eq!(format_seconds(d), want, "{d:?}");
    }
}

/// Go: `TestStartFailureIsAResultNotAPanic`.
#[test]
fn start_failure_is_a_result_not_a_panic() {
    let _serial = serial();
    let res = Runner::new("").run(
        &Command::args(["definitely-not-a-real-binary-xyz"]),
        &Options::default(),
    );
    assert!(
        !res.success && res.exit_code == -1 && !res.stderr.is_empty(),
        "{res:?}"
    );
}

/// Extra: the start errors Go 1.27.2 reports on Windows, word for word.
#[cfg(windows)]
#[test]
fn start_errors_read_like_go() {
    let _serial = serial();
    let run = |cmd: Command, opts: Options| {
        let res = Runner::new("").run(&cmd, &opts);
        assert!(!res.success && res.exit_code == -1, "{res:?}");
        res.stderr
    };
    let none = Options::default;
    assert_eq!(
        run(Command::args(["definitely-not-a-real-binary-xyz"]), none()),
        "exec: \"definitely-not-a-real-binary-xyz\": executable file not found in %PATH%"
    );
    assert_eq!(
        run(Command::args([r"C:\nope\x.exe"]), none()),
        r"fork/exec C:\nope\x.exe: The system cannot find the path specified."
    );
    assert_eq!(
        run(Command::args(Vec::<String>::new()), none()),
        "empty command"
    );
    assert_eq!(run(Command::args([""]), none()), "exec: no command");
    let cmd_exe = orchestra_platform::find::resolve("cmd.exe").unwrap();
    let cmd_exe = cmd_exe.to_str().unwrap();
    let bad_dir = Options {
        cwd: r"D:\no-such-dir-xyz".to_owned(),
        ..none()
    };
    assert_eq!(
        run(Command::args(["cmd.exe", "/c", "echo hi"]), bad_dir.clone()),
        format!("fork/exec {cmd_exe}: The directory name is invalid.")
    );
    assert_eq!(
        run(Command::shell("echo hi"), bad_dir),
        format!("fork/exec {cmd_exe}: The directory name is invalid.")
    );
    assert_eq!(
        run(Command::args(["cmd.exe", "a\0b"]), none()),
        format!("fork/exec {cmd_exe}: invalid argument")
    );
    let mut nul_env = none();
    nul_env.env.insert("A".to_owned(), "b\0".to_owned());
    assert_eq!(
        run(Command::args(["cmd.exe", "/c", "echo"]), nul_env),
        "exec: environment variable contains NUL"
    );
}

/// Extra: Windows exit codes are unsigned, as Go reports them, and an environment key
/// with `=` sets the variable before it, as in Go.
#[cfg(windows)]
#[test]
fn exit_codes_and_env_read_like_go() {
    let _serial = serial();
    let r = Runner::new("");
    let res = r.run(&Command::shell("exit -1073741510"), &Options::default());
    assert_eq!(res.exit_code, 3_221_225_786, "{res:?}");
    let res = r.run(&Command::shell("exit -1"), &Options::default());
    assert_eq!(res.exit_code, 4_294_967_295, "{res:?}");
    let mut opts = Options::default();
    opts.env.insert("A=B".to_owned(), "c".to_owned());
    let res = r.run(&Command::args(["cmd.exe", "/c", "echo %A%"]), &opts);
    assert_eq!(res.stdout, "B=c\r\n", "{res:?}");
}

/// Go: `TestTimeoutKillsGrandchildrenOfAShellCommand`.
#[test]
fn timeout_kills_grandchildren_of_a_shell_command() {
    let _serial = serial();
    let temp = TempDir::new();
    let marker = temp.join("grandchild_survived");
    // A shell string, like pipeline commands ("npm run handoff"): shell -> child -> grandchild.
    let command = format!("{} -test.run=NONE", quoted(&helper()));
    let started = Instant::now();
    let res = Runner::new(&temp.text()).run(
        &Command::shell(&command),
        &Options {
            timeout: Duration::from_secs(1),
            env: env("child", Some(&marker)),
            ..Options::default()
        },
    );
    assert!(
        !res.success && res.exit_code == -1,
        "expected a timeout: {res:?}"
    );
    assert_within(started, Duration::from_secs(8), "the timeout");
    assert!(
        res.stdout.contains("partial output"),
        "partial stdout lost: {:?}",
        res.stdout
    );
    assert_never_written(
        &marker,
        Duration::from_secs(4),
        "grandchild kept running after the timeout",
    );
}

/// Go: `TestPayloadKeepsTheLast64KB`.
#[test]
fn payload_keeps_the_last_64kb() {
    let big = format!("{}éEND", "a".repeat(70 * 1024));
    let p = RunResult {
        stdout: big,
        stderr: "short".to_owned(),
        ..RunResult::default()
    }
    .payload();
    let Some(Value::String(out)) = p.get("stdout") else {
        panic!("{p:?}");
    };
    assert!(
        out.len() <= PAYLOAD_TAIL_BYTES && out.ends_with("éEND"),
        "len={}",
        out.len()
    );
    assert_eq!(p.get("stderr"), Some(&Value::String("short".to_owned())));
    assert_eq!(p.get("parsed_json"), Some(&Value::Null));
}

/// Extra: a cut that would split a character moves forward to the next one, as in Go.
#[test]
fn tail_never_splits_a_character() {
    assert_eq!(tail("abc", 5), "abc");
    assert_eq!(tail("aéb", 2), "b");
    assert_eq!(tail("aéb", 3), "éb");
    assert_eq!(tail("€x", 2), "x");
}

/// Extra: the payload as Go's `json.Marshal` writes it, with Python's separators.
#[test]
fn payload_encodes_like_go() {
    let mut parsed = Map::new();
    parsed.insert("b".to_owned(), Value::Number(1.0));
    parsed.insert(
        "a".to_owned(),
        Value::Array(vec![Value::String("x".to_owned())]),
    );
    let res = RunResult {
        command: "c".to_owned(),
        exit_code: 3,
        stdout: "o".to_owned(),
        stderr: "e".to_owned(),
        duration_seconds: 0.1,
        success: false,
        parsed_json: Some(parsed),
        cleanup: None,
    };
    let mut out = String::new();
    gojson::encode_object(&res.payload(), &mut out).unwrap();
    // Go: {"command":"c","duration_seconds":0.1,"exit_code":3,"parsed_json":{"a":["x"],"b":1},"stderr":"e","stdout":"o","success":false}
    assert_eq!(
        out,
        r#"{"command": "c", "duration_seconds": 0.1, "exit_code": 3, "parsed_json": {"a": ["x"], "b": 1}, "stderr": "e", "stdout": "o", "success": false}"#
    );
    let res = RunResult {
        exit_code: -1,
        duration_seconds: 1e-7,
        ..RunResult::default()
    };
    let mut out = String::new();
    gojson::encode_object(&res.payload(), &mut out).unwrap();
    assert_eq!(
        out,
        r#"{"command": "", "duration_seconds": 1e-7, "exit_code": -1, "parsed_json": null, "stderr": "", "stdout": "", "success": false}"#
    );
}

/// Extra: output that isn't UTF-8 is cleaned like Go's `strings.ToValidUTF8`: each run of
/// bad bytes becomes one U+FFFD.
#[test]
fn invalid_utf8_is_replaced_like_go() {
    assert_eq!(
        to_valid_utf8(b"a\xff\xfeb\xe2\x82c\xe2\x82"),
        "a\u{fffd}b\u{fffd}c\u{fffd}"
    );
    assert_eq!(to_valid_utf8("é€😀".as_bytes()), "é€😀");
}

/// Go: `TestRunScriptUsesPythonForPyFiles`.
#[test]
fn run_script_uses_python_for_py_files() {
    let _serial = serial();
    if find_python().is_err() {
        eprintln!("skipped: no python on PATH");
        return;
    }
    let temp = TempDir::new();
    std::fs::write(
        temp.join("hello.py"),
        "import sys; print('py', sys.argv[1])\n",
    )
    .unwrap();
    let res =
        Runner::new(&temp.text()).run_script("hello.py", &["arg1".to_owned()], &Options::default());
    assert!(res.success && res.stdout.trim() == "py arg1", "{res:?}");
}

/// Extra: the command shown for a script, and Go's `New` paths.
#[test]
fn run_script_and_new_paths_read_like_go() {
    let _serial = serial();
    let temp = TempDir::new();
    let r = Runner::new(&temp.text());
    let res = r.run_script("missing.sh", &["x".to_owned()], &Options::default());
    let path = gopath_join(&temp.text(), "missing.sh");
    assert_eq!(res.command, format!("{path} x"));
    assert!(!res.success, "{res:?}");
    let cwd = std::env::current_dir().unwrap();
    assert_eq!(Runner::new("").default_cwd, cwd.to_str().unwrap());
    assert_eq!(
        Runner::new("rel").default_cwd,
        gopath_join(cwd.to_str().unwrap(), "rel")
    );
    #[cfg(windows)]
    assert_eq!(
        Runner::new(r"D:\agent-orchestra\.\x\..\y").default_cwd,
        r"D:\agent-orchestra\y"
    );
}

fn gopath_join(dir: &str, file: &str) -> String {
    use orchestra_platform::gopath::{self, Style};
    gopath::join(Style::NATIVE, dir, file)
}

/// Go: `TestRunEndsWhatTheCommandLeftRunning`. A command that exits normally can leave
/// a background process behind (for example `npm run dev &`). `run` must not return
/// while it still runs.
#[test]
fn run_ends_what_the_command_left_running() {
    let _serial = serial();
    let temp = TempDir::new();
    let marker = temp.join("leftover_survived");
    let res = Runner::new(&temp.text()).run(
        &Command::args([helper(), "-test.run=NONE".to_owned()]),
        &Options {
            env: env("spawn-exit", Some(&marker)),
            ..Options::default()
        },
    );
    assert!(res.success && res.cleanup.is_none(), "{res:?}");
    assert_never_written(
        &marker,
        Duration::from_secs(4),
        "a process the command left running survived run",
    );
}

/// Go: `unconfirmed`. Really stops the tree, but reports that it couldn't confirm it.
fn unconfirmed(group: &Group, timeout: Duration) -> Result<(), Unconfirmed> {
    let mut failures = Vec::new();
    if let Err(err) = group.confirm_stopped(timeout) {
        failures.push(err.to_string());
    }
    failures.push(UNCONFIRMED.to_owned());
    Err(Unconfirmed::new(failures))
}

/// Go: `TestUnconfirmedCleanupIsNeverASuccess`, all 4 cases.
#[test]
fn unconfirmed_cleanup_is_never_a_success() {
    let _serial = serial();
    let cases: [(&str, Command, Duration, &str); 4] = [
        ("exit 0", Command::args([helper()]), Duration::ZERO, "json"),
        ("exit 3", Command::args([helper()]), Duration::ZERO, "exit3"),
        (
            "timeout",
            Command::args([helper()]),
            Duration::from_millis(200),
            "sleep",
        ),
        ("shell", Command::shell("echo hello"), Duration::ZERO, ""),
    ];
    for (name, cmd, timeout, mode) in cases {
        let temp = TempDir::new();
        let mut r = Runner::new(&temp.text());
        r.confirm = Some(unconfirmed);
        let mut opts = Options {
            timeout,
            ..Options::default()
        };
        if !mode.is_empty() {
            opts.env = env(mode, None);
        }
        let res = r.run(&cmd, &opts);
        assert!(!res.success && res.cleanup.is_some(), "{name}: {res:?}");
        assert!(
            res.stderr.contains("[cleanup]"),
            "{name}: stderr does not say why: {:?}",
            res.stderr
        );
        if name == "exit 0" {
            assert!(
                res.exit_code == 0 && res.parsed_json.is_some(),
                "the real exit code and output were lost: {res:?}"
            );
        }
    }
    // Without a cleanup problem, nothing changes.
    let res = helper_run("json", Options::default());
    assert!(
        res.success && res.cleanup.is_none() && !res.stderr.contains("[cleanup]"),
        "{res:?}"
    );
}

/// Extra: how the cleanup note is added to stderr, as Go's `errors.Join` and
/// `TrimSpace` write it.
#[test]
fn cleanup_note_reads_like_go() {
    let _serial = serial();
    let temp = TempDir::new();
    let mut r = Runner::new(&temp.text());
    r.confirm = Some(unconfirmed);
    let opts = Options {
        env: env("exit3", None),
        ..Options::default()
    };
    let res = r.run(&Command::args([helper()]), &opts);
    assert_eq!(
        res.stderr,
        "bad\n[cleanup] could not confirm that all started processes have stopped"
    );
    assert_eq!(
        res.cleanup.unwrap().to_string(),
        "could not confirm that all started processes have stopped"
    );
}

/// Go: `TestWaitIsLimitedOnlyAfterTheCommandWasStopped`.
#[test]
fn wait_is_limited_only_after_the_command_was_stopped() {
    // A command that exits on its own after its deadline would have been far away is
    // never limited, however small the limits.
    let started = Instant::now();
    let waited = wait_process(
        || (started.elapsed() >= Duration::from_millis(200)).then_some("exit status 1"),
        Instant::now() + Duration::from_secs(60),
        || false,
        Limits {
            grace: Duration::from_millis(1),
            bound: Duration::from_millis(1),
        },
        || {},
        || {},
    );
    assert!(
        matches!(
            waited,
            Waited::Exited {
                status: "exit status 1",
                cancelled: None,
                ..
            }
        ),
        "a running command was limited: {waited:?}"
    );
    // Once stopped, a command that never exits is given up on.
    let (mut cancels, mut kills) = (0, 0);
    let waited = wait_process(
        || None::<()>,
        Instant::now(),
        || false,
        Limits {
            grace: Duration::from_millis(10),
            bound: Duration::from_millis(30),
        },
        || cancels += 1,
        || kills += 1,
    );
    assert!(matches!(waited, Waited::Stuck), "{waited:?}");
    assert_eq!(
        (cancels, kills),
        (1, 1),
        "the group and then the process are killed"
    );
    assert_eq!(
        stuck_error(Duration::from_secs(15)).to_string(),
        "could not confirm that all started processes have stopped: the command did not \
         exit within 15s of being stopped"
    );
}

/// No Go test: Go's `context.WithTimeout` never fails on a long limit. A limit too long
/// for the clock becomes a far deadline instead of a panic, and the command runs as
/// usual.
#[test]
fn a_huge_timeout_runs_the_command() {
    let _serial = serial();
    let res = helper_run(
        "json",
        Options {
            timeout: Duration::MAX,
            ..Options::default()
        },
    );
    assert!(res.success && res.exit_code == 0, "{res:?}");
    assert_eq!(
        res.parsed_json.and_then(|m| m.get("tests").cloned()),
        Some(Value::Number(3.0))
    );
}

/// The deadline helper behind `a_huge_timeout_runs_the_command`: it never panics and
/// never comes before its start.
#[test]
fn later_saturates_instead_of_overflowing() {
    let now = Instant::now();
    assert_eq!(
        super::super::later(now, Duration::from_secs(5)),
        now + Duration::from_secs(5)
    );
    let far = super::super::later(now, Duration::MAX);
    assert!(
        far > now + Duration::from_secs(60 * 60 * 24 * 365),
        "{far:?}"
    );
    assert!(super::super::later(far, Duration::MAX) >= far);
}

/// No Go test; pins a difference listed in PORTING.md (pending). Measured on Windows:
/// Go 1.27.2 runs `x.cmd` (and `build.bat`) itself even when `x.cmd.exe`
/// (`build.bat.exe`) sits next to it. Rust 1.100.1's `std::process::Command` adds `.exe`
/// to any path that doesn't end in it and runs that file when it exists, so the `.exe`
/// runs. Without the `.exe` both run the batch file.
#[cfg(windows)]
#[test]
fn a_batch_file_path_runs_an_exe_beside_it_unlike_go() {
    let _serial = serial();
    let temp = TempDir::new();
    for name in ["x.cmd", "build.bat"] {
        let script = temp.join(name);
        std::fs::write(&script, "@echo ran the batch file\r\n").unwrap();
        let run = || {
            Runner::new(&temp.text()).run(
                &Command::args([script.to_str().unwrap().to_owned()]),
                &Options {
                    env: env("json", None),
                    ..Options::default()
                },
            )
        };
        let alone = run();
        assert_eq!(
            alone.stdout.trim(),
            "ran the batch file",
            "{name}: {alone:?}"
        );
        std::fs::copy(helper(), temp.join(&format!("{name}.exe"))).unwrap();
        let beside = run();
        assert!(beside.success, "{name}: {beside:?}");
        assert!(
            beside.stdout.contains(r#"{"tests": 3, "ok": true}"#),
            "{name}: the .exe beside it ran (Go would run the batch file): {beside:?}"
        );
    }
}

/// No Go test; pins a difference listed in PORTING.md (pending). Go and Rust refuse the
/// same arguments to a `.cmd` file (the shim guard, Go PR #36); this checks what still
/// differs in the ones they pass. Measured on Windows with a script
/// `@echo 1=[%1] 2=[%2] n1=[%~1]` and the arguments `<arg> next`:
/// - `x=y`: Go 1.27.2 passes it bare, so cmd.exe splits it (`1=[x] 2=[y]`). Rust
///   1.100.1's standard library quotes it (`1=["x=y"] 2=[next] n1=[x=y]`). The same
///   for `a,b` and `a;b`.
/// - `C:\p\`: Go `n1=[C:\p\]`; Rust doubles the last backslash inside its quotes,
///   `n1=[C:\p\\]`.
/// - `(a)`: Go `1=[(a)]`; Rust `1=["(a)"]`, the same after `%~1`.
#[cfg(windows)]
#[test]
fn batch_file_arguments_go_through_std_escaping() {
    let _serial = serial();
    let temp = TempDir::new();
    let script = temp.join("probe.cmd");
    std::fs::write(&script, "@echo 1=[%1] 2=[%2] n1=[%~1]\r\n").unwrap();
    let script = script.to_str().unwrap().to_owned();
    let run = |arg: &str| {
        Runner::new(&temp.text()).run(
            &Command::args([script.clone(), arg.to_owned(), "next".to_owned()]),
            &Options::default(),
        )
    };
    for (arg, rust) in [
        ("x=y", r#"1=["x=y"] 2=[next] n1=[x=y]"#),
        ("a,b", r#"1=["a,b"] 2=[next] n1=[a,b]"#),
        ("a;b", r#"1=["a;b"] 2=[next] n1=[a;b]"#),
        (r"C:\p\", r#"1=["C:\p\\"] 2=[next] n1=[C:\p\\]"#),
        ("(a)", r#"1=["(a)"] 2=[next] n1=[(a)]"#),
        ("plain", "1=[plain] 2=[next] n1=[plain]"),
    ] {
        let res = run(arg);
        assert!(res.success, "{arg:?}: {res:?}");
        assert_eq!(res.stdout.trim(), rust, "{arg:?}: {res:?}");
    }
    // What either would mangle is refused by both, with Go's text.
    let amp = run("a&b");
    assert_eq!(
        (amp.exit_code, amp.stderr.as_str()),
        (
            -1,
            r#"refusing to pass "a&b" to probe.cmd: argument would be interpreted by cmd.exe; send text like this on stdin instead"#
        ),
        "{amp:?}"
    );
}

/// No Go test: Go doesn't print options. Their debug text never shows env values, which
/// may hold keys; names and the rest stay visible.
#[test]
fn options_debug_hides_env_values() {
    let opts = Options {
        cwd: "work".to_owned(),
        env: [("OPENROUTER_API_KEY".to_owned(), "fake-key-123".to_owned())].into(),
        timeout: Duration::from_secs(2),
        ..Options::default()
    };
    let text = format!("{opts:?}");
    assert!(!text.contains("fake-key-123"), "{text}");
    assert_eq!(
        text,
        r#"Options { cwd: "work", env: {"OPENROUTER_API_KEY": "<redacted>"}, timeout: 2s }"#
    );
}

/// Go: the `defer` in `Run` confirms the tree stopped whatever happens. If `run` unwinds
/// after the command started, what it left running is still ended (on Windows closing
/// the job does it too; on Linux and macOS only the guard does).
#[test]
fn a_run_that_unwinds_still_ends_the_tree() {
    let _serial = serial();
    let temp = TempDir::new();
    let marker = temp.join("leftover_survived");
    let mut r = Runner::new(&temp.text());
    r.before_confirm = Some(|| panic!("injected panic before the confirm"));
    let opts = Options {
        env: env("spawn-exit", Some(&marker)),
        ..Options::default()
    };
    let cmd = Command::args([helper(), "-test.run=NONE".to_owned()]);
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| r.run(&cmd, &opts)));
    assert!(unwound.is_err(), "the injected panic didn't happen");
    assert_never_written(
        &marker,
        Duration::from_secs(4),
        "a process the command left running survived a run that unwound",
    );
}
