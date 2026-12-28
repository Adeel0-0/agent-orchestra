//! A test tool that plays the commands the runner tests start (Go: the helper-process
//! modes in `internal/runner/runner_test.go`'s `TestMain`). Go's tests start their own
//! test binary for this; Rust's test harness prints to stdout before any test runs,
//! which would change the output these tests check, so the helper is this example.
//! `cargo test` builds it next to the test binaries.
//!
//! The mode is the `ORCHESTRA_RUNNER_HELPER` variable, as in Go. Without it, the tool
//! does nothing. Arguments are ignored, except by `args`. It only ever writes the file named by `MARKER`.
//!
//! - `child`: starts a `grandchild` that shares its output, prints a line, then waits 30 s.
//! - `spawn-exit`: starts a `grandchild` with no output and exits at once.
//! - `grandchild`: writes `MARKER` if it is still alive 3 s later.
//! - `mark-now`: writes `MARKER` at once.
//! - `sleep`, `sleep-long`: wait 10 s or 120 s.
//! - `echo-lines`: answers every stdin line with `got:<line>` until stdin closes.
//! - `json`: prints a line of noise, then a JSON object.
//! - `echo-stdin`: reads all of stdin, then prints `line one` and `stdin=<stdin>`.
//! - `args`: prints each argument on its own line, quoted as Rust does.
//! - `exit3`: prints `bad` on stderr and exits with 3.

use std::io::{self, BufRead as _, Read as _, Write as _};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::Duration;

const HELPER_ENV: &str = "ORCHESTRA_RUNNER_HELPER";

fn main() -> ExitCode {
    let mode = std::env::var(HELPER_ENV).unwrap_or_default();
    match mode.as_str() {
        "child" => {
            if let Err(err) = grandchild(false) {
                println!("grandchild failed: {err}");
                return ExitCode::from(2);
            }
            println!("partial output");
            thread::sleep(Duration::from_secs(30));
        }
        "spawn-exit" => {
            // Go's grandchild gets only the handles it is given (none here), so it
            // doesn't hold the caller's pipes; on Windows Rust would hand it copies.
            if orchestra_platform::process::stop_inheriting_std_handles().is_err()
                || grandchild(true).is_err()
            {
                return ExitCode::from(2);
            }
            println!("left a background process");
        }
        "grandchild" => {
            thread::sleep(Duration::from_secs(3));
            mark("alive");
        }
        "mark-now" => mark("ran"),
        "args" => {
            for arg in std::env::args().skip(1) {
                println!("{arg:?}");
            }
        }
        "sleep" => thread::sleep(Duration::from_secs(10)),
        "sleep-long" => thread::sleep(Duration::from_secs(120)),
        "echo-lines" => {
            for line in io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                println!("got:{line}");
            }
        }
        "json" => {
            println!("noise line");
            println!(r#"{{"tests": 3, "ok": true}}"#);
        }
        "echo-stdin" => {
            let mut data = Vec::new();
            let _ = io::stdin().read_to_end(&mut data);
            println!("line one");
            println!("stdin={}", String::from_utf8_lossy(&data));
        }
        "exit3" => {
            eprint!("bad");
            let _ = io::stderr().flush();
            return ExitCode::from(3);
        }
        _ => {}
    }
    ExitCode::SUCCESS
}

/// Starts this tool again as a `grandchild`, with no stdin. With `quiet` it gets no
/// stdout or stderr either (Go's nil `Stdout`); otherwise it shares this process's.
fn grandchild(quiet: bool) -> io::Result<()> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.env(HELPER_ENV, "grandchild").stdin(Stdio::null());
    if quiet {
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
    }
    cmd.spawn().map(drop)
}

fn mark(text: &str) {
    if let Some(marker) = std::env::var_os("MARKER") {
        let _ = std::fs::write(marker, text);
    }
}
