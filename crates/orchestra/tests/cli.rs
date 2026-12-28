//! Runs the `orchestra` binary in temporary folders, as Go's `cmd/orchestra/cli_test.go`
//! runs the Go binary. Each test names the Go test it matches; the others check texts
//! and results printed by the Go program (`e7498f6`, Go 1.27.2, Windows amd64).

#![allow(
    clippy::unwrap_used,
    reason = "a panic is how a test fails; clippy exempts only the #[test] functions here"
)]

use std::fs;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use orchestra::core::config;
use orchestra::gojson::{self, Value};

const BIN: &str = env!("CARGO_BIN_EXE_orchestra");

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A fresh folder under the system's temporary folder, removed at the end.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("orchestra-cli-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug)]
struct Outcome {
    code: i32,
    out: String,
    err: String,
}

fn cli(dir: &Path, args: &[&str]) -> Outcome {
    let out = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    Outcome {
        code: out.status.code().unwrap(),
        out: String::from_utf8(out.stdout).unwrap(),
        err: String::from_utf8(out.stderr).unwrap(),
    }
}

fn object(text: &str) -> std::collections::BTreeMap<String, Value> {
    gojson::decode(text.as_bytes())
        .unwrap()
        .into_object()
        .unwrap()
}

/// Go: `TestCLIMessagesAndExitCodes`.
#[test]
fn cli_messages_and_exit_codes() {
    let temp = TempDir::new();
    let dir = temp.path();
    let r = cli(
        dir,
        &[
            "claim", "AUTH-001", "--agent", "claude", "--scope", "OAuth2",
        ],
    );
    assert!(
        r.code == 0 && r.out == "[OK] Agent 'claude' claimed writer lock for task 'AUTH-001'.\n",
        "claim: {r:?}"
    );
    let r = cli(dir, &["claim", "X", "--agent", "codex"]);
    assert!(
        r.code == 1
            && r.err.starts_with(
                "[FAILED] Cannot acquire lock: held by agent 'claude' for task 'AUTH-001'."
            ),
        "refused claim: {r:?}"
    );
    let r = cli(dir, &["release", "--agent", "codex"]);
    assert!(
        r.code == 1 && r.err.contains("held by 'claude', not 'codex'"),
        "refused release: {r:?}"
    );
    let r = cli(dir, &["status"]);
    assert!(
        r.code == 0
            && r.out.contains("Is Locked:    True")
            && r.out.contains("  Agent:      claude"),
        "status: {r:?}"
    );
    let r = cli(dir, &["--agent", "x"]);
    assert_eq!(r.code, 2, "bad command should be a usage error: {r:?}");
    let r = cli(dir, &["release", "--status", "bogus"]);
    assert_eq!(r.code, 2, "bad choice should be a usage error: {r:?}");
    let r = cli(
        dir,
        &[
            "release",
            "--agent",
            "claude",
            "--status",
            "paused",
            "--summary",
            "wip",
        ],
    );
    assert!(
        r.code == 0 && r.out == "[OK] Writer lock released for task 'AUTH-001'. Event emitted.\n",
        "release: {r:?}"
    );
    let r = cli(
        dir,
        &[
            "emit",
            "REVIEW_VERDICT",
            r#"{"accepted": true}"#,
            "--agent",
            "codex",
        ],
    );
    assert!(
        r.code == 0 && r.out.contains("(REVIEW_VERDICT)"),
        "emit: {r:?}"
    );
    let r = cli(dir, &["emit", "X", "{bad"]);
    assert!(
        r.code == 1 && r.err.starts_with("[FAILED] Invalid JSON payload:"),
        "bad payload: {r:?}"
    );

    let r = cli(dir, &["status", "--json"]);
    let st = object(&r.out);
    assert_eq!(st.get("is_locked"), Some(&Value::Bool(false)), "{}", r.out);
    let Some(Value::Object(latest)) = st.get("latest_event") else {
        panic!("status --json: {}", r.out);
    };
    assert_eq!(
        latest.get("event_type"),
        Some(&Value::String("REVIEW_VERDICT".to_owned()))
    );
}

/// Go: `TestInitAndConfigErrors`.
#[test]
fn init_and_config_errors() {
    let temp = TempDir::new();
    let dir = temp.path();
    let r = cli(dir, &["init"]);
    assert!(
        r.code == 0 && r.out == "[OK] Created orchestra.json with starter defaults.\n",
        "init: {r:?}"
    );
    let r = cli(dir, &["init"]);
    assert!(
        r.code == 1 && r.out.contains("already exists"),
        "second init: {r:?}"
    );
    let r = cli(dir, &["init", "--force"]);
    assert_eq!(r.code, 0, "init --force: {r:?}");
    config::load(dir.to_str().unwrap()).expect("init wrote an unloadable config");

    fs::write(temp.join("orchestra.json"), r#"{"git": {"#).unwrap();
    // Phase 5 is halted: a broken file is exit 1 with a message, not Python's exit 2.
    let r = cli(dir, &["status"]);
    assert!(
        r.code == 1 && r.err.starts_with("[FAILED] Invalid configuration:"),
        "broken config: {r:?}"
    );
    fs::write(temp.join("orchestra.json"), r#"{"unknown_key": true}"#).unwrap();
    let r = cli(dir, &["status"]);
    assert_eq!(
        r.code, 0,
        "unknown keys must be accepted while phase 5 is halted: {r:?}"
    );
}

#[test]
fn init_messages_match_go() {
    let temp = TempDir::new();
    fs::create_dir(temp.join("orchestra.json")).unwrap();
    let r = cli(temp.path(), &["init"]);
    assert_eq!(r.code, 1);
    assert_eq!(
        r.out,
        "orchestra.json already exists. Use --force to overwrite.\n"
    );
    assert_eq!(r.err, "");
}

#[test]
fn emit_payload_errors_match_go() {
    let temp = TempDir::new();
    let dir = temp.path();
    let failed = |msg: &str| format!("[FAILED] Invalid JSON payload: {msg}\n");
    for (payload, msg) in [
        (
            "{bad}",
            "invalid character 'b' looking for beginning of object key string",
        ),
        (
            r#"{"a": 1,}"#,
            "invalid character '}' looking for beginning of object key string",
        ),
        (
            r#"{"a": 1} x"#,
            "invalid character 'x' after top-level value",
        ),
        (r#"{"a""#, "unexpected end of JSON input"),
        ("[1]", "payload must be a JSON object"),
        (r#""é""#, "payload must be a JSON object"),
        ("null", "payload must be a JSON object"),
        (
            r#"{"n": 1e999}"#,
            "json: cannot unmarshal number 1e999 into Go struct field .n of type float64",
        ),
        (
            r#"{"a": {"b": [0, 1e999]}}"#,
            "json: cannot unmarshal number 1e999 into .a.b.1 of type float64",
        ),
    ] {
        let r = cli(dir, &["emit", "X", payload]);
        assert_eq!((r.code, r.out.as_str()), (1, ""), "{payload}");
        assert_eq!(r.err, failed(msg), "{payload}");
    }
    // An empty payload is an empty object; "-" is an event type like any other.
    for args in [&["emit", "X", ""][..], &["emit", "-"]] {
        let r = cli(dir, args);
        assert_eq!(r.code, 0, "{r:?}");
        assert!(r.out.starts_with("[OK] Emitted event evt_"), "{r:?}");
        assert!(r.out.ends_with(" (CUSTOM_EVENT)\n"), "{r:?}");
    }
    let r = cli(
        dir,
        &["emit", "TASK_PROGRESS", r#"{"a": 1}"#, "--agent", "日本"],
    );
    assert!(r.out.ends_with(" (TASK_PROGRESS)\n"), "{r:?}");
    let log = fs::read_to_string(temp.join(".orchestra/events.jsonl")).unwrap();
    let last = object(log.lines().last().unwrap());
    assert_eq!(
        last.get("source_agent"),
        Some(&Value::String("日本".to_owned()))
    );
}

/// Go converts the lease with `int(float64)`; on amd64 a lease too large for that
/// becomes the smallest int, so the lock is already expired (measured with Go).
#[cfg(target_arch = "x86_64")]
#[test]
fn a_lease_too_large_wraps_as_in_go() {
    let temp = TempDir::new();
    let dir = temp.path();
    let r = cli(dir, &["claim", "A", "--lease", "9223372036854775807"]);
    assert_eq!(
        r.out,
        "[OK] Agent 'agent' claimed writer lock for task 'A'.\n"
    );
    let lock = object(&fs::read_to_string(temp.join(".orchestra/writer.lock")).unwrap());
    let Some(Value::Number(expires)) = lock.get("expires_at") else {
        panic!("{lock:?}");
    };
    assert!(*expires < -9.2e18, "{expires}");
    let r = cli(dir, &["status"]);
    assert!(
        r.out.contains("Is Locked:    False\n  Task:       A\n"),
        "{r:?}"
    );
    // So another agent may claim it.
    assert_eq!(cli(dir, &["claim", "B", "--agent", "other"]).code, 0);
}

#[cfg(windows)]
#[test]
fn start_checks_the_config_first() {
    let temp = TempDir::new();
    let dir = temp.path();
    fs::write(temp.join("orchestra.json"), r#"{"git": {"#).unwrap();
    let r = cli(dir, &["start"]);
    assert_eq!(r.code, 1);
    assert!(
        r.err.starts_with("[FAILED] Invalid configuration: "),
        "{r:?}"
    );
    assert!(
        r.err
            .ends_with("orchestra.json: invalid JSON: unexpected end of JSON input\n"),
        "{r:?}"
    );
}

/// Writes a script for `run` that prints padded text, writes `oops` on stderr and
/// exits with 3, and one that prints its arguments.
fn scripts(temp: &TempDir) -> (&'static str, &'static str) {
    if cfg!(windows) {
        fs::write(
            temp.join("s.cmd"),
            "@echo   hello  \r\n@echo oops 1>&2\r\n@exit /b 3\r\n",
        )
        .unwrap();
        fs::write(temp.join("args.cmd"), "@echo %*\r\n").unwrap();
        ("s.cmd", "args.cmd")
    } else {
        for (name, body) in [
            (
                "s.sh",
                "#!/bin/sh\necho '  hello  '\necho oops >&2\nexit 3\n",
            ),
            ("args.sh", "#!/bin/sh\necho \"$@\"\n"),
        ] {
            fs::write(temp.join(name), body).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                fs::set_permissions(temp.join(name), fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        ("s.sh", "args.sh")
    }
}

#[test]
fn run_prints_trimmed_output_and_returns_the_exit_code() {
    let temp = TempDir::new();
    let (script, args) = scripts(&temp);
    let r = cli(temp.path(), &["run", script, "a", "b"]);
    assert_eq!(r.code, 3, "{r:?}");
    assert_eq!(r.out, format!("[RUN] Running script: {script}...\nhello\n"));
    assert_eq!(r.err, "oops\n");

    let r = cli(temp.path(), &["run", args, "--", "-x", "--y"]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(
        r.out,
        format!("[RUN] Running script: {args}...\n-- -x --y\n")
    );
    assert_eq!(r.err, "");
}

/// Reads `listen`'s lines until `want` lines arrived or 10 s passed.
fn read_lines(rx: &mpsc::Receiver<String>, want: usize) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut lines = Vec::new();
    while lines.len() < want {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(line) => lines.push(line),
            Err(_) => break,
        }
    }
    lines
}

/// Ends `listen` even when an assertion fails, so it doesn't hold the test's output.
struct KillOnDrop(std::process::Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn listen_streams_events() {
    let temp = TempDir::new();
    let dir = temp.path();
    let old = r#"{"b": 1.0, "a": "é", "c": [1e21, "<&>"]}"#;
    assert_eq!(cli(dir, &["emit", "OLD_ONE", old]).code, 0);
    for (args, first) in [
        // Measured with Go: escaped as Python's json.dumps does.
        (
            &["listen", "--all"][..],
            Some("[CUSTOM_EVENT] (cli) -> {\"a\": \"\\u00e9\", \"b\": 1, \"c\": [1e+21, \"<&>\"]}"),
        ),
        (&["listen"], None),
    ] {
        let mut child = KillOnDrop(
            Command::new(BIN)
                .args(args)
                .current_dir(dir)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let stdout = child.0.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut want =
            vec!["[LISTEN] Listening to Agent Orchestra event bus (Ctrl+C to stop)...".to_owned()];
        want.extend(first.map(str::to_owned));
        assert_eq!(read_lines(&rx, want.len()), want, "{args:?}");
        // Without --all it starts at the end of the log just after the first line.
        std::thread::sleep(Duration::from_millis(700));
        assert_eq!(
            cli(
                dir,
                &[
                    "emit",
                    "TASK_PROGRESS",
                    r#"{"n": [1, null]}"#,
                    "--agent",
                    "codex"
                ]
            )
            .code,
            0
        );
        assert_eq!(
            read_lines(&rx, 1),
            ["[TASK_PROGRESS] (codex) -> {\"n\": [1, null]}"],
            "{args:?}"
        );
        drop(child);
        reader.join().unwrap();
    }
}

/// `orchestra` running with its stdout read line by line on another thread.
struct Running {
    child: KillOnDrop,
    lines: mpsc::Receiver<String>,
    reader: Option<std::thread::JoinHandle<()>>,
}

impl Running {
    /// Starts `args` in `dir`, on Windows in its own process group, so a test can send it
    /// Ctrl+Break without reaching itself.
    fn spawn(dir: &Path, args: &[&str]) -> Self {
        let mut cmd = Command::new(BIN);
        cmd.args(args)
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            cmd.creation_flags(CREATE_NEW_PROCESS_GROUP);
        }
        let mut child = KillOnDrop(cmd.spawn().unwrap());
        let stdout = child.0.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            lines,
            reader: Some(reader),
        }
    }

    /// Sends what Go reads as `os.Interrupt`: Ctrl+Break on Windows (Ctrl+C can't be
    /// sent to one process group), else SIGINT.
    fn interrupt(&self) {
        let id = self.child.0.id();
        #[cfg(windows)]
        orchestra_platform::interrupt::send_ctrl_break(id).unwrap();
        #[cfg(unix)]
        assert!(
            Command::new("kill")
                .args(["-INT", &id.to_string()])
                .status()
                .unwrap()
                .success()
        );
    }

    /// Waits up to 10 s for the program to end, then returns its exit code, the rest of
    /// its stdout and its stderr.
    fn finish(mut self) -> (Option<i32>, Vec<String>, String) {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut status = None;
        while Instant::now() < deadline {
            status = self.child.0.try_wait().unwrap();
            if status.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let Some(status) = status else {
            return (None, Vec::new(), String::new());
        };
        if let Some(reader) = self.reader.take() {
            reader.join().unwrap();
        }
        let rest = self.lines.try_iter().collect();
        let mut err = String::new();
        if let Some(mut stderr) = self.child.0.stderr.take() {
            std::io::Read::read_to_string(&mut stderr, &mut err).unwrap();
        }
        (status.code(), rest, err)
    }
}

/// Go: `cmdStart` runs the daemon, which saves its cursor first, until Ctrl+C.
/// It stops `start` and `listen` cleanly: `start` exits with 0 and prints nothing more,
/// `listen` prints `Stopped.` and exits with 0.
#[test]
fn start_and_listen_run_until_interrupted() {
    let temp = TempDir::new();
    let dir = temp.path();
    let cursor = temp.join(".orchestra").join("daemon_cursor.json");
    let mut start = Running::spawn(dir, &["start", "--interval", "0x1p-2"]);
    assert_eq!(
        read_lines(&start.lines, 1),
        ["[ORCHESTRA] Agent Orchestra Conductor started (watching ['.'])..."]
    );
    // The cursor is saved before the first tick.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !cursor.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(fs::read_to_string(&cursor).unwrap(), "{\"offset\": 0}");
    assert_eq!(start.child.0.try_wait().unwrap(), None, "start ended early");
    let listen = Running::spawn(dir, &["listen"]);
    assert_eq!(
        read_lines(&listen.lines, 1),
        ["[LISTEN] Listening to Agent Orchestra event bus (Ctrl+C to stop)..."]
    );
    for (running, want) in [(start, &[][..]), (listen, &["", "Stopped."][..])] {
        running.interrupt();
        let (code, rest, err) = running.finish();
        assert_eq!(code, Some(0), "{err}");
        assert_eq!(rest, want);
        assert_eq!(err, "");
    }
}

/// `main` stops the program's own stdin, stdout and stderr from being inherited, so a
/// program that `orchestra` starts doesn't hold them, as with Go (see
/// `docs/rust/PORTING.md`). The started script asks PowerShell to look through its own
/// handles for one that refers to the file `orchestra` writes its stdout to.
#[cfg(windows)]
#[test]
fn a_started_program_does_not_hold_the_programs_stdout() {
    const PROBE: &str = r#"
$source = @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class HandleProbe {
    [DllImport("kernel32.dll")]
    static extern uint GetFileType(IntPtr handle);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
    static extern uint GetFinalPathNameByHandleW(IntPtr handle, StringBuilder path, uint size, uint flags);
    public static string Find(string name) {
        var path = new StringBuilder(1024);
        for (long value = 4; value < 65536; value += 4) {
            var handle = new IntPtr(value);
            if (GetFileType(handle) != 1) { continue; } // FILE_TYPE_DISK only
            path.Clear();
            uint n = GetFinalPathNameByHandleW(handle, path, 1024, 0);
            if (n > 0 && n < 1024 && path.ToString().EndsWith(name, StringComparison.OrdinalIgnoreCase)) {
                return path.ToString();
            }
        }
        return null;
    }
}
'@
Add-Type -TypeDefinition $source
$found = [HandleProbe]::Find('orchestra-stdout-probe.txt')
if ($found) { "holds $found" } else { 'holds nothing' }
"#;
    let temp = TempDir::new();
    fs::write(temp.join("probe.ps1"), PROBE).unwrap();
    fs::write(
        temp.join("probe.cmd"),
        "@powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"%~dp0probe.ps1\"\r\n",
    )
    .unwrap();
    let out_path = temp.join("orchestra-stdout-probe.txt");
    let out = fs::File::create(&out_path).unwrap();
    let status = Command::new(BIN)
        .args(["run", "probe.cmd"])
        .current_dir(temp.path())
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let printed = fs::read_to_string(&out_path).unwrap();
    assert_eq!(
        printed,
        "[RUN] Running script: probe.cmd...\nholds nothing\n",
        "exit {:?}, stderr {}",
        status.status,
        String::from_utf8_lossy(&status.stderr)
    );
}

/// How a raw Windows command line is split into arguments. Go's `os.Args` uses the
/// rules from before 2008 (inside quotes, `""` is a quote and ends the quoted part);
/// Rust's `args_os` uses the newer ones (the part stays quoted). They agree unless `""`
/// appears inside a quoted argument, which programs that quote arguments themselves
/// (Go, Rust, Python) never write. Each case gives Go's measured task, or, where the
/// two differ, Rust's measured result with Go's next to it (PORTING.md, pending).
#[cfg(windows)]
#[test]
fn windows_command_lines_split_like_go_except_doubled_quotes_inside_quotes() {
    use std::os::windows::process::CommandExt as _;
    let same = [
        (r#""a\"b""#, r#"a"b"#),
        (r#"a\\"b c""#, r"a\b c"),
        (r#""a b\\""#, r"a b\"),
        (r#""x"y"z""#, "xyz"),
        (r#"a\\\"b"#, r#"a\"b"#),
        (r#""a""b""#, r#"a"b"#),
        ("é\u{65e5}", "é\u{65e5}"),
    ];
    for (raw, task) in same {
        let temp = TempDir::new();
        let out = Command::new(BIN)
            .raw_arg(format!("claim {raw}"))
            .current_dir(temp.path())
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            format!("[OK] Agent 'agent' claimed writer lock for task '{task}'.\n"),
            "{raw}"
        );
    }
    // Go: one task, `a"b c` and `" x`. Rust: two arguments, so a usage error.
    for (raw, extra) in [(r#""a"""b c""#, "c"), (r#""""" x"#, "x")] {
        let temp = TempDir::new();
        let out = Command::new(BIN)
            .raw_arg(format!("claim {raw}"))
            .current_dir(temp.path())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{raw}");
        assert!(
            String::from_utf8(out.stderr)
                .unwrap()
                .ends_with(&format!("error: unrecognized arguments: {extra}\n")),
            "{raw}"
        );
    }
}

/// No Go test of the text: a complete release that can't record the work tree still
/// succeeds, and warns that the daemon won't publish it. Other statuses never ship, so
/// they don't warn.
#[test]
fn release_warns_when_the_work_tree_cannot_be_recorded() {
    let tmp = TempDir::new();
    let init = Command::new("git")
        .args(["init", "-q"])
        .current_dir(tmp.path())
        .status()
        .unwrap();
    assert!(init.success());
    fs::write(tmp.path().join(".git").join("index"), "not an index").unwrap();
    for (status, warning) in [
        ("paused", ""),
        (
            "complete",
            "[WARN] Could not record the work tree; the daemon will not publish this handoff.\n",
        ),
    ] {
        assert_eq!(cli(tmp.path(), &["claim", "T"]).code, 0);
        let r = cli(tmp.path(), &["release", "--status", status]);
        assert_eq!(r.code, 0, "{r:?}");
        assert_eq!(
            r.out,
            "[OK] Writer lock released for task 'T'. Event emitted.\n"
        );
        assert_eq!(r.err, warning, "{status}");
    }
}

/// Go: `cmdServe`. `serve` prints its address and launch token, answers there, refuses a
/// second server on the same data folder, and exits with 0 on Ctrl+C.
#[test]
fn serve_runs_until_interrupted() {
    let temp = TempDir::new();
    let args = ["serve", "--data-dir", "data"];
    let server = Running::spawn(temp.path(), &args);
    let lines = read_lines(&server.lines, 3);
    let host = lines[0].strip_prefix("Orchestra API: http://").unwrap();
    assert!(lines[1].starts_with("Authorization: Bearer "));
    assert_eq!(
        lines[2],
        "Keep this launch token private. Ctrl+C stops the server. This command serves the API only."
    );
    assert!(host.starts_with("127.0.0.1:"), "{host}");
    std::net::TcpStream::connect(host).unwrap();

    let second = cli(temp.path(), &args);
    assert_eq!((second.code, second.out.as_str()), (2, ""), "{second:?}");
    assert!(second.err.starts_with("[FAILED] "), "{second:?}");

    server.interrupt();
    let (code, rest, err) = server.finish();
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert!(rest.is_empty(), "{rest:?}");
    std::net::TcpStream::connect(host).unwrap_err();
}

/// No Go test: Go's `os.TempDir` reads an empty `TMPDIR` as `/tmp`. Taken as the current
/// folder, the copied index would end up in the recorded tree, and nothing would ship.
#[cfg(unix)]
#[test]
fn an_empty_tmpdir_does_not_change_the_recorded_tree() {
    let temp = TempDir::new();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(temp.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    fs::write(temp.join("a.txt"), "a").unwrap();
    assert_eq!(cli(temp.path(), &["claim", "T"]).code, 0);
    let released = Command::new(BIN)
        .arg("release")
        .current_dir(temp.path())
        .env("TMPDIR", "")
        .status()
        .unwrap();
    assert!(released.success());
    git(&["add", "a.txt"]);
    let tree = git(&["write-tree"]);
    let log = fs::read_to_string(temp.join(".orchestra").join("events.jsonl")).unwrap();
    assert!(log.contains(&format!("\"tree\": \"{tree}\"")), "{log}");
}

/// Go: `TestShortcutCreatesAndRemovesTheLauncher`. Every folder it could use is temporary.
#[test]
fn shortcut_creates_and_removes_the_launcher() {
    let temp = TempDir::new();
    let home = temp.path();
    let app_data = home.join("AppData").join("Roaming");
    let data = home.join(".local").join("share");
    let run = |args: &[&str]| {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(home)
            .env("APPDATA", &app_data) // the Windows Start menu lives under it
            .env("HOME", home)
            .env("USERPROFILE", home)
            .env("XDG_DATA_HOME", &data)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (out.status.code(), text(out.stdout), text(out.stderr))
    };
    let path = if cfg!(windows) {
        app_data.join(r"Microsoft\Windows\Start Menu\Programs\Agent Orchestra.lnk")
    } else if cfg!(target_os = "macos") {
        home.join("Applications").join("Agent Orchestra.command")
    } else {
        data.join("applications").join("agent-orchestra.desktop")
    };
    let (code, out, err) = run(&["shortcut"]);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert_eq!(
        out,
        format!(
            "Added {}\nIt opens the Orchestra workspace in your browser. Remove it with: orchestra shortcut --remove\n",
            path.display()
        )
    );
    assert!(fs::metadata(&path).unwrap().len() > 0);
    // Removing again is not an error.
    for _ in 0..2 {
        let removed = format!("Removed {}\n", path.display());
        assert_eq!(
            run(&["shortcut", "--remove"]),
            (Some(0), removed, String::new())
        );
        assert!(!path.exists());
    }
}

/// Go: `TestHiddenPromptRefusesNonTerminal`. It stops before any keyring call.
#[test]
fn openrouter_key_refuses_a_stdin_that_is_no_terminal() {
    let temp = TempDir::new();
    let r = cli(temp.path(), &["openrouter-key"]);
    assert_eq!((r.code, r.out.as_str()), (2, ""));
    assert_eq!(
        r.err,
        "Run orchestra openrouter-key in an interactive terminal; the key is entered hidden.\n"
    );
}

/// What `count` programs started at the same time print and how they end, in order.
fn at_once(dir: &Path, count: usize, args: impl Fn(usize) -> Vec<String> + Sync) -> Vec<Outcome> {
    std::thread::scope(|scope| {
        let running: Vec<_> = (0..count)
            .map(|i| {
                let args = args(i);
                scope.spawn(move || cli(dir, &args.iter().map(String::as_str).collect::<Vec<_>>()))
            })
            .collect();
        running
            .into_iter()
            .map(|program| program.join().unwrap())
            .collect()
    })
}

/// The events in the log, oldest first. Each line must be a whole one.
fn logged(dir: &Path) -> Vec<std::collections::BTreeMap<String, Value>> {
    fs::read_to_string(dir.join(".orchestra").join("events.jsonl"))
        .unwrap()
        .lines()
        .map(object)
        .collect()
}

/// Go: `TestOnlyOneProgramWinsTheWriterLock`.
#[test]
fn only_one_program_wins_the_writer_lock() {
    for _ in 0..5 {
        let temp = TempDir::new();
        let dir = temp.path();
        let claims = at_once(dir, 8, |i| {
            ["claim", &format!("T-{i}"), "--agent", &format!("agent-{i}")]
                .map(str::to_owned)
                .into()
        });
        assert!(claims.iter().all(|c| matches!(c.code, 0 | 1)), "{claims:?}");
        let winners: Vec<usize> = (0..8).filter(|&i| claims[i].code == 0).collect();
        assert_eq!(winners.len(), 1, "{claims:?}");
        let winner = Value::String(format!("agent-{}", winners[0]));
        let lock = fs::read_to_string(dir.join(".orchestra").join("writer.lock")).unwrap();
        assert_eq!(object(&lock).get("agent_id"), Some(&winner));
        let events = logged(dir);
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0].get("source_agent"), Some(&winner));
    }
}

/// Go: `TestParallelEventsAreNeverMixedUpOrLost`.
#[test]
fn events_written_at_once_are_never_mixed_up_or_lost() {
    const COUNT: usize = 16;
    let temp = TempDir::new();
    let dir = temp.path();
    let payload = format!("{{\"text\": \"{}\"}}", "é".repeat(400));
    let emitted = at_once(dir, COUNT, |i| {
        [
            "emit",
            "TASK_PROGRESS",
            &payload,
            "--agent",
            &format!("agent-{i}"),
        ]
        .map(str::to_owned)
        .into()
    });
    assert!(emitted.iter().all(|e| e.code == 0), "{emitted:?}");
    let events = logged(dir);
    assert_eq!(events.len(), COUNT);
    for key in ["event_id", "source_agent"] {
        let different: std::collections::BTreeSet<String> = events
            .iter()
            .map(|event| format!("{:?}", event[key]))
            .collect();
        assert_eq!(different.len(), COUNT, "{key}");
    }
}

/// Go: `TestALockIsFreedWhenItsHolderCrashes`. A server that was killed must not keep the next
/// one from starting.
#[test]
fn a_killed_server_frees_its_data_folder() {
    let temp = TempDir::new();
    let args = ["serve", "--data-dir", "data"];
    let mut first = Running::spawn(temp.path(), &args);
    assert_eq!(read_lines(&first.lines, 1).len(), 1);
    let (code, _, err) = Running::spawn(temp.path(), &args).finish();
    assert_eq!(code, Some(2), "two servers use one folder: {err}");
    first.child.0.kill().unwrap();
    first.child.0.wait().unwrap();
    let next = Running::spawn(temp.path(), &args);
    assert_eq!(read_lines(&next.lines, 1).len(), 1);
}
