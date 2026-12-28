//! Each test names the Go test in `internal/tools` (`shell_test.go`, `cleanup_test.go`)
//! it matches. Like Go's `TestMain` helper, the test binary is the child program: the
//! `helper_child` test acts on `ORCHESTRA_TOOLS_HELPER`, which the shell command sets.
//! Waits are generous; a slow machine can only make a kill test pass late, not fail.

use super::*;
use crate::tools::test_support::TempDir;
use std::fs;
use std::sync::mpsc;

const HELPER_ENV: &str = "ORCHESTRA_TOOLS_HELPER";
const HELPER_TEST: &str = "tools::shell::tests::helper_child";

/// The child program of the shell tests. Does nothing in a normal test run.
#[allow(
    clippy::zombie_processes,
    reason = "the grandchild is left running on purpose"
)]
#[test]
fn helper_child() {
    let Ok(mode) = std::env::var(HELPER_ENV) else {
        return;
    };
    let (mode, arg) = mode.split_once(':').unwrap_or((&mode, ""));
    match mode {
        "print" => println!("{}", "x".repeat(10000)),
        "sleep" => thread::sleep(Duration::from_secs(arg.parse().unwrap_or(30))),
        "chatty" => {
            for _ in 0..1000 {
                println!("line");
                thread::sleep(Duration::from_millis(2));
            }
        }
        "started" => {
            println!("started");
            thread::sleep(Duration::from_secs(5));
            fs::write("finished", "done").unwrap();
        }
        "launch" => {
            // A grandchild sharing our output, left running when we exit.
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([HELPER_TEST, "--exact", "--nocapture", "--quiet"])
                .env(HELPER_ENV, "grandchild")
                .spawn()
                .unwrap();
            fs::write("child.pid", child.id().to_string()).unwrap();
            while fs::metadata(".started").is_err() {
                thread::sleep(Duration::from_millis(10));
            }
            println!("launched");
        }
        "grandchild" => {
            fs::write(".started", "").unwrap();
            thread::sleep(Duration::from_secs(GRANDCHILD_SECS));
            fs::write("survived", "").unwrap();
        }
        "flood" => {
            // Far more than the pipe and the chunk queue hold, at once, then stay alive.
            use std::io::Write as _;
            let mut out = std::io::stdout().lock();
            out.write_all(&vec![b'x'; FLOOD_BYTES]).unwrap();
            out.flush().unwrap();
            drop(out);
            thread::sleep(Duration::from_secs(30));
        }
        "exit" => std::process::exit(arg.parse().unwrap()),
        other => panic!("unknown helper mode {other}"),
    }
    std::process::exit(0);
}

/// How long the "grandchild" helper waits before it writes `survived`: well past the
/// 4 s deadline of the timeout test, even on a slow machine.
const GRANDCHILD_SECS: u64 = 8;

/// What the "flood" helper writes: over 300 KB, so the reader blocks on a full queue.
const FLOOD_BYTES: usize = 400 * 1024;

/// A shell command that runs `helper_child` in `mode` (Go: `helperCommand`).
fn helper_command(mode: &str) -> String {
    let exe = std::env::current_exe().unwrap();
    let exe = exe.to_str().unwrap();
    if cfg!(windows) {
        format!("$env:{HELPER_ENV}='{mode}'; & \"{exe}\" {HELPER_TEST} --exact --nocapture --quiet")
    } else {
        format!("{HELPER_ENV}='{mode}' \"{exe}\" {HELPER_TEST} --exact --nocapture --quiet")
    }
}

fn echo_command(text: &str) -> String {
    if cfg!(windows) {
        format!("Write-Output '{text}'")
    } else {
        format!("echo {text}")
    }
}

fn new_shell() -> (Shell, TempDir) {
    let dir = TempDir::new();
    (Shell::new(&dir.0), dir)
}

fn run(sh: &Shell, command: &str, timeout: Option<&Arg>) -> Result<ToolResult, ShellError> {
    sh.run(&Cancel::new(), command, timeout, &mut |_| {})
}

fn number(text: &str) -> Arg {
    Arg::Number(text.to_owned())
}

/// Go: `TestCommandTimeoutOverrideIsBounded`.
#[test]
fn command_timeout_override_is_bounded() {
    let (mut sh, _dir) = new_shell();
    sh.timeout = Some(Arg::Float(0.01));
    let r = run(&sh, &echo_command("extended"), Some(&number("10"))).unwrap();
    assert!(r.ok, "{r:?}");
    for bad in [
        Arg::Int(0),
        Arg::Int(-1),
        Arg::Int(601),
        Arg::Bool(true),
        Arg::String("60".to_owned()),
        number("0"),
        number("600.5"),
    ] {
        let err = run(&sh, &echo_command("bad"), Some(&bad)).unwrap_err();
        assert_eq!(
            err.to_string(),
            "timeout must be greater than zero and at most 600 seconds",
            "{bad:?}"
        );
    }
    assert_eq!(
        run(&sh, "   ", None).unwrap_err().to_string(),
        "command must be a non-empty string"
    );
    assert_eq!(
        run(&sh, &"x".repeat(MAX_COMMAND_BYTES + 1), None)
            .unwrap_err()
            .to_string(),
        "Command exceeds 128 KiB limit"
    );
}

/// Go: `TestUnicodeOutputIsUTF8`.
#[cfg(windows)]
#[test]
fn unicode_output_is_utf8() {
    let (sh, _dir) = new_shell();
    let r = run(&sh, "Write-Output 'café ✓'", None).unwrap();
    assert!(r.ok && r.output.contains("café ✓"), "{r:?}");
}

/// Go: `TestCancelDoesNotDeadlockWhileOutputIsStreaming`.
#[test]
fn cancel_does_not_deadlock_while_output_is_streaming() {
    let (sh, _dir) = new_shell();
    let cancel = Cancel::new();
    let (first_tx, first) = mpsc::channel();
    let (done_tx, done) = mpsc::channel();
    thread::scope(|s| {
        s.spawn(|| {
            let mut sent = false;
            let result = sh.run(&cancel, &helper_command("chatty"), None, &mut |_| {
                if !sent {
                    sent = true;
                    let _ = first_tx.send(());
                }
                thread::sleep(Duration::from_millis(5)); // a slow consumer
            });
            let _ = done_tx.send(result);
        });
        first
            .recv_timeout(Duration::from_secs(10))
            .expect("no output");
        thread::sleep(Duration::from_millis(200));
        cancel.cancel();
        let err = done
            .recv_timeout(Duration::from_secs(10))
            .expect("cancel deadlocked")
            .unwrap_err();
        assert!(err.is_cancelled() && !err.is_unconfirmed(), "{err}");
        assert_eq!(err.to_string(), "context canceled");
    });
}

/// Cancelling while the reader is blocked on a full queue (a flood of output and a
/// slow consumer) still returns promptly (Rust review, 2026-12-11).
#[test]
fn cancel_returns_while_the_reader_is_blocked() {
    let (sh, _dir) = new_shell();
    let cancel = Cancel::new();
    let (first_tx, first) = mpsc::channel();
    let (done_tx, done) = mpsc::channel();
    thread::scope(|s| {
        s.spawn(|| {
            let mut sent = false;
            let result = sh.run(&cancel, &helper_command("flood"), None, &mut |_| {
                if !sent {
                    sent = true;
                    let _ = first_tx.send(());
                }
                thread::sleep(Duration::from_millis(50)); // much slower than the flood
            });
            let _ = done_tx.send(result);
        });
        first
            .recv_timeout(Duration::from_secs(10))
            .expect("no output");
        // By now the queue and the pipe are full and the reader waits on the queue.
        thread::sleep(Duration::from_millis(300));
        let cancelled = Instant::now();
        cancel.cancel();
        let err = done
            .recv_timeout(Duration::from_secs(15))
            .expect("run did not return after cancel")
            .unwrap_err();
        assert!(err.is_cancelled() && !err.is_unconfirmed(), "{err}");
        assert!(cancelled.elapsed() < Duration::from_secs(10));
    });
}

/// Go: `TestOutputStreamsBeforeCommandFinishesAndCancelKills`.
#[test]
fn output_streams_before_command_finishes_and_cancel_kills() {
    let (sh, dir) = new_shell();
    let cancel = Cancel::new();
    let (first_tx, first) = mpsc::channel();
    let (done_tx, done) = mpsc::channel();
    thread::scope(|s| {
        s.spawn(|| {
            let result = sh.run(&cancel, &helper_command("started"), None, &mut |text| {
                let _ = first_tx.send(text.to_owned());
            });
            let _ = done_tx.send(result);
        });
        // The test harness prints a header first.
        let mut text = String::new();
        while !text.contains("started") {
            text += &first
                .recv_timeout(Duration::from_secs(10))
                .expect("no live output");
        }
        assert!(
            fs::metadata(dir.join("finished")).is_err(),
            "finished before cancel"
        );
        cancel.cancel();
        done.recv_timeout(Duration::from_secs(10))
            .expect("cancel did not return")
            .unwrap_err();
    });
    thread::sleep(Duration::from_millis(5500));
    assert!(
        fs::metadata(dir.join("finished")).is_err(),
        "cancelled command kept running"
    );
}

/// Go: `TestShellEnvironmentExcludesSecretSuffixes`. What a model runs must not see the user's
/// keys.
#[test]
fn a_real_command_never_sees_the_users_keys() {
    let folder = TempDir::new();
    let Some(_dir) = crate::test_child::in_child_with(
        "tools::shell::tests::a_real_command_never_sees_the_users_keys",
        std::path::Path::new(&folder.0),
        &[
            ("REVIEW_TEST_TOKEN", "do-not-inherit".into()),
            ("REVIEW_TEST_API_KEY", "do-not-inherit".into()),
            ("REVIEW_PUBLIC", "visible".into()),
        ],
    ) else {
        return;
    };
    let (sh, _dir) = new_shell();
    // Only the names of this test: all of them could be cut at the output limit.
    let print = if cfg!(windows) {
        "Get-ChildItem Env:REVIEW* | ForEach-Object { $_.Name + '=' + $_.Value }"
    } else {
        "env | grep '^REVIEW'"
    };
    let shown = run(&sh, print, None).unwrap();
    // The messages must not show it: test logs are public.
    assert!(shown.ok);
    assert!(shown.output.contains("REVIEW_PUBLIC=visible"));
    assert!(!shown.output.contains("REVIEW_TEST"));
    assert!(!shown.output.contains("do-not-inherit"));
}

/// Go: `TestCommandRunsInProjectAndCapsOutput`.
#[test]
fn command_runs_in_project_and_caps_output() {
    let (mut sh, _dir) = new_shell();
    sh.output_limit = 200;
    let mut live = String::new();
    let r = sh
        .run(&Cancel::new(), &helper_command("print"), None, &mut |t| {
            live.push_str(t)
        })
        .unwrap();
    assert!(r.ok, "{r:?}");
    assert!(
        r.output.len() < 300 && r.output.ends_with("\n[output truncated]"),
        "{r:?}"
    );
    assert_eq!(live, r.output);
    let pwd = if cfg!(windows) {
        "(Get-Location).Path"
    } else {
        "pwd"
    };
    let r = run(&sh, pwd, None).unwrap();
    assert!(
        r.output.trim().eq_ignore_ascii_case(&sh.root),
        "{:?} vs {}",
        r.output,
        sh.root
    );
}

/// Go: `TestNonZeroExitIsFailure`.
#[test]
fn non_zero_exit_is_failure() {
    let (sh, _dir) = new_shell();
    let r = run(&sh, &helper_command("exit:3"), None).unwrap();
    assert!(!r.ok, "{r:?}");
}

/// Go: `TestTimeoutReturnsFailure`.
#[test]
fn timeout_returns_failure() {
    let (mut sh, _dir) = new_shell();
    sh.timeout = Some(Arg::Float(0.2));
    let start = Instant::now();
    let r = run(&sh, &helper_command("sleep"), None).unwrap();
    assert!(
        !r.ok && r.output.ends_with("\n[command timed out after 0.2s]"),
        "{r:?}"
    );
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "timeout not enforced"
    );
}

/// Go: `TestTimeoutKillsDescendantAfterParentHasExited`. The grandchild writes
/// `survived` `GRANDCHILD_SECS` seconds after it starts unless it is killed.
#[test]
fn timeout_kills_descendant_after_parent_has_exited() {
    let (mut sh, dir) = new_shell();
    sh.timeout = Some(Arg::Int(4));
    let r = run(&sh, &helper_command("launch"), None).unwrap();
    // The parent exits at once, but the grandchild holds the output open.
    assert!(!r.ok && r.output.contains("launched"), "{r:?}");
    assert!(
        r.output.ends_with("\n[command timed out after 4s]"),
        "{r:?}"
    );
    assert!(fs::metadata(dir.join("child.pid")).is_ok());
    thread::sleep(Duration::from_secs(GRANDCHILD_SECS + 1));
    assert!(
        fs::metadata(dir.join("survived")).is_err(),
        "descendant survived the timeout"
    );
}

/// Cancelling kills the grandchild too.
#[test]
fn cancel_kills_descendants() {
    let (sh, dir) = new_shell();
    let cancel = Cancel::new();
    let err = sh
        .run(&cancel, &helper_command("launch"), None, &mut |text| {
            if text.contains("launched") {
                cancel.cancel();
            }
        })
        .unwrap_err();
    assert!(err.is_cancelled(), "{err}");
    thread::sleep(Duration::from_secs(GRANDCHILD_SECS + 1));
    assert!(
        fs::metadata(dir.join("survived")).is_err(),
        "descendant survived the cancel"
    );
}

/// A shell that really stops its commands but says it couldn't confirm it.
fn unconfirmed_shell() -> (Shell, TempDir) {
    let (mut sh, dir) = new_shell();
    sh.stop_tree = Some(Arc::new(|group: &Group, timeout: Duration| {
        let stopped = group.confirm_stopped(timeout).map_err(|e| e.to_string());
        Err(match stopped {
            Ok(()) => UNCONFIRMED.to_owned(),
            Err(e) => format!("{e}\n{UNCONFIRMED}"),
        })
    }));
    (sh, dir)
}

/// Go: `TestStopReturnsWhenTheCommandCannotBeStopped`: a stop that stops nothing
/// gives up on the main process after the stop timeout.
#[test]
fn stop_returns_when_the_command_cannot_be_stopped() {
    let (mut sh, _dir) = new_shell();
    sh.stop_tree = Some(Arc::new(|_: &Group, _| Ok(())));
    sh.stop_timeout = Some(Duration::from_millis(100));
    let start = Instant::now();
    // The helper ends by itself after 3 seconds.
    let err = run(&sh, &helper_command("sleep:3"), Some(&Arg::Float(0.2))).unwrap_err();
    assert!(start.elapsed() < Duration::from_secs(3), "stop hung");
    assert!(err.is_unconfirmed(), "{err}");
    assert_eq!(
        err.to_string(),
        format!("{UNCONFIRMED}: the main process did not exit within 100ms")
    );
}

/// Go: `TestFailedCleanupIsReportedHoweverTheCommandEnds` (3 cases).
#[test]
fn failed_cleanup_is_reported_however_the_command_ends() {
    for case in ["normal exit", "timeout", "cancel"] {
        let (mut sh, _dir) = unconfirmed_shell();
        let err = match case {
            "normal exit" => run(&sh, &echo_command("hi"), None).unwrap_err(),
            "timeout" => run(&sh, &helper_command("sleep"), Some(&Arg::Float(0.2))).unwrap_err(),
            _ => {
                let cancel = Cancel::new();
                cancel.cancel();
                let err = sh
                    .run(&cancel, &helper_command("sleep"), None, &mut |_| {})
                    .unwrap_err();
                assert!(
                    err.is_cancelled(),
                    "{case}: the cancellation was lost: {err}"
                );
                err
            }
        };
        assert!(err.is_unconfirmed(), "{case}: {err}");
        assert!(sh.cleanup().unwrap_err().is_unconfirmed(), "{case}");
        sh.stop_tree = None; // even if stopping works again, the first failure counts
        let again = run(&sh, &echo_command("again"), None).unwrap_err();
        assert!(again.is_unconfirmed(), "{case}: a later command ran");
    }
}

/// Go: `TestFailedCleanupIsKeptWhenOutputHandlingPanics`.
#[test]
fn failed_cleanup_is_kept_when_output_handling_panics() {
    let (sh, _dir) = unconfirmed_shell();
    let panicked = panic::catch_unwind(AssertUnwindSafe(|| {
        let _ = sh.run(&Cancel::new(), &echo_command("hi"), None, &mut |_| {
            panic!("display failed")
        });
    }));
    assert!(panicked.is_err());
    assert!(sh.cleanup().unwrap_err().is_unconfirmed());
}

/// Go: `TestCleanupSucceedsAfterOrdinaryCommands`.
#[test]
fn cleanup_succeeds_after_ordinary_commands() {
    let (sh, _dir) = new_shell();
    run(&sh, &echo_command("hi"), None).unwrap();
    run(&sh, &helper_command("sleep"), Some(&Arg::Float(0.2))).unwrap();
    sh.cleanup().unwrap();
}

/// Go: `TestEveryStopProblemCountsAsFailedCleanup` (2 cases).
#[test]
fn every_stop_problem_counts_as_failed_cleanup() {
    for case in ["another error", "panic"] {
        let (mut sh, _dir) = new_shell();
        let panics = case == "panic";
        sh.stop_tree = Some(Arc::new(move |group: &Group, timeout: Duration| {
            group.confirm_stopped(timeout).unwrap();
            if panics {
                panic!("stop failed");
            }
            Err("unexpected".to_owned())
        }));
        let result = panic::catch_unwind(AssertUnwindSafe(|| run(&sh, &echo_command("hi"), None)));
        match result {
            Ok(Err(err)) => {
                assert!(err.is_unconfirmed(), "{case}: {err}");
                assert_eq!(err.to_string(), format!("{UNCONFIRMED}: unexpected"));
            }
            Ok(Ok(r)) => panic!("{case}: ran: {r:?}"),
            Err(_) => assert!(panics, "{case}: panicked"),
        }
        assert!(sh.cleanup().unwrap_err().is_unconfirmed(), "{case}");
    }
}

/// Live text and the result agree when a multibyte character is split across reads.
#[test]
fn live_output_matches_the_result() {
    let (sh, _dir) = new_shell();
    let mut live = String::new();
    let r = sh
        .run(&Cancel::new(), &echo_command("one two"), None, &mut |t| {
            live.push_str(t)
        })
        .unwrap();
    assert_eq!(live, r.output);
    assert!(r.output.contains("one two"), "{r:?}");
}

#[test]
fn nul_in_a_command_is_refused_like_go() {
    let (sh, _dir) = new_shell();
    let err = run(&sh, "echo a\0b", None).unwrap_err();
    assert!(err.to_string().ends_with(": invalid argument"), "{err}");
    sh.cleanup().unwrap();
}

/// A thread that can't start ends the command at once and is reported, and the run
/// returns (Rust review, 2026-12-11; Go's goroutines can't fail to start).
#[test]
fn a_thread_that_cannot_start_stops_the_command() {
    for role in ["waiter", "reader"] {
        let (mut sh, dir) = new_shell();
        sh.fail_thread = Some(role);
        let started = Instant::now();
        let err = run(&sh, &helper_command("started"), None).unwrap_err();
        assert!(
            err.to_string()
                .starts_with(&format!("could not start the command's {role} thread: ")),
            "{err}"
        );
        assert!(!err.is_unconfirmed(), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5), "{role}");
        thread::sleep(Duration::from_secs(6));
        assert!(
            fs::metadata(dir.join("finished")).is_err(),
            "{role}: the command kept running"
        );
        sh.cleanup().unwrap();
    }
}

/// A command that can't start reports Go's `cmd.Start` text: `fork/exec <shell>: ` and
/// the system's reason. Windows: measured with Go 1.27 (`tooltool shell` on a missing
/// root). Linux and macOS: from Go's source; the shell sets `SysProcAttr`, so
/// `os.StartProcess` skips its `chdir` check and the child's ENOENT is wrapped as
/// `fork/exec /bin/sh`.
#[test]
fn a_command_that_cannot_start_reports_gos_text() {
    let dir = TempDir::new();
    let sh = Shell::new(&dir.join("missing"));
    let err = run(&sh, &echo_command("hi"), None).unwrap_err();
    let program = shell_program().unwrap();
    let reason = if cfg!(windows) {
        "The directory name is invalid."
    } else {
        "no such file or directory"
    };
    assert_eq!(
        err.to_string(),
        format!("fork/exec {}: {reason}", program.to_string_lossy())
    );
    assert!(!err.is_unconfirmed() && !err.is_cancelled(), "{err:?}");
}
