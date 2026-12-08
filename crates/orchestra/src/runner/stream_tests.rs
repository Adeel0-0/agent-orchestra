//! Each test names the Go test in `internal/runner` (`stream_test.go`, `cleanup_test.go`)
//! it matches. Extra tests check values printed by Go 1.27.2 on Windows.

use super::super::test_support::{
    TempDir, assert_never_written, assert_within, env, helper, serial,
};
use super::*;
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Go: `unblockLimit`.
const UNBLOCK_LIMIT: Duration = Duration::from_secs(20);

fn helper_argv() -> Vec<String> {
    vec![helper(), "-test.run=NONE".to_owned()]
}

fn start(mode: &str, marker: Option<&std::path::Path>, opts: StreamOptions) -> Process {
    let opts = StreamOptions {
        env: env(mode, marker),
        ..opts
    };
    start_stream(&helper_argv(), &opts).unwrap()
}

/// Go: `TestStreamReadsLinesAndStdin`.
#[test]
fn stream_reads_lines_and_stdin() {
    let _serial = serial();
    let stdin = "hello & | % \"q\"";
    let p = start(
        "echo-stdin",
        None,
        StreamOptions {
            stdin: Some(stdin.to_owned()),
            ..StreamOptions::default()
        },
    );
    let mut lines = Vec::new();
    p.lines(|l| {
        lines.push(l.to_owned());
        true
    })
    .unwrap();
    let code = p.wait();
    assert!(
        code == 0 && lines == ["line one".to_owned(), format!("stdin={stdin}")],
        "code {code} lines {lines:?} stderr {:?}",
        p.stderr()
    );
}

/// Go: `TestStreamKillEndsTheWholeTree`.
#[test]
fn stream_kill_ends_the_whole_tree() {
    let _serial = serial();
    let temp = TempDir::new();
    let marker = temp.join("grandchild_survived");
    let p = Arc::new(start("child", Some(&marker), StreamOptions::default()));
    let (got, first) = mpsc::channel();
    let reader = Arc::clone(&p);
    thread::spawn(move || {
        let _ = reader.lines(|l| {
            let _ = got.send(l.to_owned());
            false
        });
    });
    let line = first
        .recv_timeout(Duration::from_secs(20))
        .expect("no output");
    assert!(line.contains("partial output"), "first line {line:?}");
    let start = Instant::now();
    let _ = p.kill();
    assert_within(start, Duration::from_secs(8), "kill");
    assert_never_written(&marker, Duration::from_secs(4), "grandchild survived kill");
    let _ = p.kill(); // idempotent
}

/// Go: `TestStreamRefusesUnsafeArgumentsToCmdShims`.
#[cfg(windows)]
#[test]
fn stream_refuses_unsafe_arguments_to_cmd_shims() {
    let _serial = serial();
    let temp = TempDir::new();
    let shim = temp.join("tool.cmd");
    std::fs::write(&shim, "@echo off\r\necho ok\r\n").unwrap();
    let shim = shim.to_str().unwrap().to_owned();
    let Err(err) = start_stream(
        &[shim.clone(), "a&calc".to_owned()],
        &StreamOptions::default(),
    ) else {
        panic!("unsafe argument accepted");
    };
    assert!(err.to_string().contains("cmd.exe"), "{err}");
    let p = start_stream(
        &[
            shim,
            "--json".to_owned(),
            "sandbox_mode=read-only".to_owned(),
        ],
        &StreamOptions::default(),
    )
    .expect("safe arguments refused");
    p.wait();
}

/// Go: `TestStreamGuardSeesCmdShimsWithTrailingSpacesOrDots`. Windows drops trailing
/// spaces, dots and "." path segments from a file name, so "tool.cmd " and "tool.cmd\."
/// still run through cmd.exe. The guard must see such a name as a .cmd file too.
#[cfg(windows)]
#[test]
fn stream_guard_sees_cmd_shims_with_trailing_spaces_or_dots() {
    let _serial = serial();
    let temp = TempDir::new();
    for name in ["tool.cmd", "tool.bat"] {
        std::fs::write(temp.join(name), "@exit /b 0\r\n").unwrap();
    }
    let names = [
        "tool.cmd ",
        "tool.cmd.",
        "TOOL.CMD . .",
        "tool.bat  ",
        "tool.cmd\\.",
        "tool.cmd\\.\\.",
        "tool.cmd/./.",
        "tool.cmd .\\.",
    ];
    for name in names {
        // Joined by hand: a path join would clean the name.
        let argv = [format!("{}\\{name}", temp.text()), "a&b".to_owned()];
        match start_stream(&argv, &StreamOptions::default()) {
            Ok(p) => {
                p.wait();
                panic!("{name:?}: unsafe argument not refused");
            }
            Err(err) => assert!(
                matches!(err, StartStreamError::UnsafeShimArgument(_)),
                "{name:?}: {err}"
            ),
        }
    }
}

/// Go: `TestStreamMissingCommand`.
#[test]
fn stream_missing_command() {
    let _serial = serial();
    let err = start_stream(
        &["definitely-not-a-real-cli-xyz".to_owned()],
        &StreamOptions::default(),
    )
    .expect_err("missing command started");
    assert_eq!(
        err.to_string(),
        "command not found: definitely-not-a-real-cli-xyz"
    );
}

/// Extra: the other errors before starting, as Go words them.
#[test]
fn stream_start_errors_read_like_go() {
    let _serial = serial();
    let err = start_stream(&[], &StreamOptions::default()).err().unwrap();
    assert_eq!(err.to_string(), "empty command");
    let opts = StreamOptions {
        stdin: Some("x".to_owned()),
        interactive: true,
        ..StreamOptions::default()
    };
    let err = start_stream(&helper_argv(), &opts).err().unwrap();
    assert_eq!(err.to_string(), "Stdin and Interactive cannot be combined");
    #[cfg(windows)]
    {
        let cmd_exe = orchestra_platform::find::resolve("cmd.exe").unwrap();
        let opts = StreamOptions {
            cwd: r"D:\no-such-dir-xyz".to_owned(),
            ..StreamOptions::default()
        };
        let err = start_stream(&["cmd.exe".to_owned()], &opts).err().unwrap();
        assert_eq!(
            err.to_string(),
            format!(
                "fork/exec {}: The directory name is invalid.",
                cmd_exe.display()
            )
        );
    }
}

/// Go: `TestKillAfterNormalExitEndsLeftoverProcesses`.
#[test]
fn kill_after_normal_exit_ends_leftover_processes() {
    let _serial = serial();
    let temp = TempDir::new();
    let marker = temp.join("leftover_survived");
    let p = start("spawn-exit", Some(&marker), StreamOptions::default());
    let _ = p.lines(|_| true);
    let code = p.wait();
    assert_eq!(code, 0, "{}", p.stderr());
    let _ = p.kill(); // what CLIPlayer.Send does after a normal turn
    assert_never_written(
        &marker,
        Duration::from_secs(4),
        "a process the command left running survived the end of the turn",
    );
}

/// Go: `TestStreamInteractiveStdinCarriesAConversation`.
#[test]
fn stream_interactive_stdin_carries_a_conversation() {
    let _serial = serial();
    let p = Arc::new(start(
        "echo-lines",
        None,
        StreamOptions {
            interactive: true,
            ..StreamOptions::default()
        },
    ));
    let (tx, lines) = mpsc::channel();
    let reader = Arc::clone(&p);
    thread::spawn(move || {
        let _ = reader.lines(|l| tx.send(l.to_owned()).is_ok());
    });
    for word in ["first", "second & | \"q\""] {
        p.write_line(word.as_bytes()).unwrap();
        let got = lines
            .recv_timeout(Duration::from_secs(20))
            .expect("no answer");
        assert_eq!(got, format!("got:{word}"));
    }
    p.close_stdin();
    let code = p.wait();
    assert_eq!(code, 0, "{}", p.stderr());
    let err = p
        .write_line(b"late")
        .expect_err("write after close succeeded");
    assert_eq!(err.to_string(), "process stdin is closed");
}

/// Go: `startUnstoppable`. Starts a real process, then swaps its group for one that owns
/// nothing, so every attempt to stop the process fails. The returned guard stops the
/// real process when the test ends.
fn start_unstoppable(opts: StreamOptions) -> (Arc<Process>, RealGroup) {
    let mut p = start("sleep-long", None, opts);
    let real = p.swap_group(Slot::Empty);
    p.stop_timeout = Duration::from_millis(100);
    p.reap_timeout = Duration::from_millis(100);
    let p = Arc::new(p);
    let guard = RealGroup {
        group: Some(real),
        process: Arc::clone(&p),
    };
    (p, guard)
}

/// Go: the `t.Cleanup` of `startUnstoppable`.
struct RealGroup {
    group: Option<Slot>,
    process: Arc<Process>,
}

impl Drop for RealGroup {
    fn drop(&mut self) {
        self.process.reap();
        let mut failures = Vec::new();
        if let Some(Slot::Real(group)) = self.group.take()
            && let Err(err) = group.confirm_stopped(orchestra_platform::proctree::TIMEOUT)
        {
            failures.push(format!("test process not stopped: {err}"));
        }
        if self.process.reaped.wait_timeout(UNBLOCK_LIMIT).is_none() {
            failures.push("test process not reaped".to_owned());
        }
        // Go's `t.Errorf`; a test that already failed isn't made to abort.
        assert!(
            failures.is_empty() || std::thread::panicking(),
            "{failures:?}"
        );
    }
}

/// Go: `within`. Runs `f` on another thread and fails if it takes longer than
/// [`UNBLOCK_LIMIT`].
fn within<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(UNBLOCK_LIMIT)
        .unwrap_or_else(|_| panic!("{what} hung on a process that could not be stopped"))
}

/// Go: `TestKillReturnsWhenTheProcessCannotBeStopped`. A process that can't be killed
/// must not make kill (and so the turn) hang.
#[test]
fn kill_returns_when_the_process_cannot_be_stopped() {
    let _serial = serial();
    let (p, _real) = start_unstoppable(StreamOptions::default());
    let run = |f: Box<dyn FnOnce() -> Result<(), String> + Send>| {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx
    };
    let reader = Arc::clone(&p);
    let lines = run(Box::new(move || {
        reader.lines(|_| true).map_err(|e| e.to_string())
    }));
    let waiter = Arc::clone(&p);
    let wait = run(Box::new(move || match waiter.wait() {
        -1 => Ok(()),
        code => Err(format!("exit code {code} from an abandoned process")),
    }));

    let killer = Arc::clone(&p);
    let err = within("kill", move || killer.kill()).unwrap_err();
    assert!(err.to_string().starts_with(UNCONFIRMED), "kill = {err}");
    let lines_err = lines
        .recv_timeout(UNBLOCK_LIMIT)
        .expect("lines hung")
        .unwrap_err();
    assert_eq!(lines_err, UNCONFIRMED, "lines = {lines_err}");
    wait.recv_timeout(UNBLOCK_LIMIT)
        .expect("wait hung")
        .unwrap();
    assert_eq!(p.kill().unwrap_err(), err, "the first result was not kept");
}

/// Go: `TestStdinIsReleasedWhenTheProcessCannotBeStopped`. Codex reads stdin; a write it
/// never reads must not block cleanup either.
#[test]
fn stdin_is_released_when_the_process_cannot_be_stopped() {
    let _serial = serial();
    let (p, _real) = start_unstoppable(StreamOptions {
        interactive: true,
        ..StreamOptions::default()
    });
    let (tx, write) = mpsc::channel();
    let writer = Arc::clone(&p);
    thread::spawn(move || {
        // More than a pipe holds.
        let _ = tx.send(writer.write_line(&vec![b'x'; 4 << 20]));
    });
    if let Ok(res) = write.recv_timeout(Duration::from_millis(300)) {
        panic!("the write should be blocked: {res:?}");
    }
    let err = p.kill().unwrap_err();
    assert!(err.to_string().starts_with(UNCONFIRMED), "kill = {err}");
    let res = write.recv_timeout(UNBLOCK_LIMIT).expect("write_line hung");
    assert!(res.is_err(), "the blocked write reported success");
    let closer = Arc::clone(&p);
    within("close_stdin", move || closer.close_stdin());
}

/// Go: `TestKillConfirmsANormalStopAndALeftover`.
#[test]
fn kill_confirms_a_normal_stop_and_a_leftover() {
    let _serial = serial();
    for mode in ["sleep-long", "spawn-exit"] {
        let temp = TempDir::new();
        let p = start(mode, Some(&temp.join("unused")), StreamOptions::default());
        if mode == "spawn-exit" {
            let _ = p.lines(|_| true);
            p.wait();
        }
        if let Err(err) = p.kill() {
            panic!("{mode}: {err}");
        }
    }
}

/// Go: `TestKillThatPanicsIsNeverClean`. A panic while stopping must not turn into a
/// clean result on the next call.
#[test]
fn kill_that_panics_is_never_clean() {
    let _serial = serial();
    let (p, _real) = start_unstoppable(StreamOptions::default());
    // The real group is kept for the cleanup; stopping now panics.
    *p.group.lock().unwrap() = Slot::Panics;
    let first = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| p.kill()));
    assert!(
        first.is_err(),
        "kill did not panic; this test needs another way to make it"
    );
    let err = p.kill().unwrap_err();
    assert_eq!(err.to_string(), UNCONFIRMED, "second kill = {err}");
    assert!(p.abandoned.is_set(), "the process was not abandoned");
}

/// Extra: Go's `bufio.Scanner` with `ScanLines` and a size limit: CR before LF and
/// trailing CRs are dropped, empty lines are skipped, a last line without LF counts,
/// bad UTF-8 becomes U+FFFD, and a line as long as the limit is an error.
#[test]
fn scan_reads_lines_like_go_s_scanner() {
    let collect = |input: &[u8], max: usize| {
        let mut got = Vec::new();
        let res = scan(input, max, |line| {
            got.push(line);
            true
        });
        (got, res)
    };
    let (got, res) = collect(b"a\r\n\r\nb\r\r\n\n\xffc\nlast", 64);
    assert!(res.is_ok(), "{res:?}");
    assert_eq!(got, ["a", "b", "\u{fffd}c", "last"]);
    let (got, res) = collect(b"1234567\nx", 8);
    assert!(res.is_ok());
    assert_eq!(got, ["1234567", "x"]);
    let (got, res) = collect(b"ok\n12345678\nx", 8);
    assert_eq!(got, ["ok"]);
    assert_eq!(
        res.unwrap_err().to_string(),
        "bufio.Scanner: token too long"
    );
    let (got, res) = collect(b"12345678", 8);
    assert!(got.is_empty());
    assert!(res.is_err());
    // A caller that stops early stops the scan.
    let mut seen = 0;
    scan(&b"a\nb\nc\n"[..], 64, |_| {
        seen += 1;
        false
    })
    .unwrap();
    assert_eq!(seen, 1);
}

/// Extra: `pid` names the started process, and stderr is collected.
#[test]
fn pid_and_stderr_are_kept() {
    let _serial = serial();
    let p = start("exit3", None, StreamOptions::default());
    assert!(p.pid() > 0);
    assert_eq!(p.wait(), 3);
    assert_eq!(p.stderr(), "bad");
}

/// No Go test: Go doesn't print options. Their debug text never shows env values or
/// stdin, which may hold keys or prompts; names, sizes and the rest stay visible.
#[test]
fn stream_options_debug_hides_env_values_and_stdin() {
    let opts = StreamOptions {
        cwd: "work".to_owned(),
        env: [("OPENROUTER_API_KEY".to_owned(), "fake-key-123".to_owned())].into(),
        stdin: Some("secret prompt".to_owned()),
        interactive: false,
    };
    let text = format!("{opts:?}");
    assert!(
        !text.contains("fake-key-123") && !text.contains("secret prompt"),
        "{text}"
    );
    assert_eq!(
        text,
        r#"StreamOptions { cwd: "work", env: {"OPENROUTER_API_KEY": "<redacted>"}, stdin: Some("<redacted 13 bytes>"), interactive: false }"#
    );
    assert_eq!(
        format!("{:?}", StreamOptions::default()),
        r#"StreamOptions { cwd: "", env: {}, stdin: None, interactive: false }"#
    );
}
