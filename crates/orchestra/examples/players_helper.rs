//! A fake agent CLI for the player tests (Go: the helper modes in
//! `internal/players/cliplayer_test.go`'s `TestMain`, after `tests/fake_cli.py`). Go's
//! tests start their own test binary for this; Rust's test harness prints to stdout
//! before any test runs, so the fake is this example. `cargo test` builds it next to the
//! test binaries.
//!
//! - `replay <fixture.jsonl> [exit_code]`: prints the fixture, writes `fake stderr line`
//!   on stderr, then exits with the code (default 0).
//! - `echo`: prints stdin back as a Codex agent message.
//! - `hang <marker>`: starts a `grandchild` that writes the marker if it outlives the
//!   cancel, prints one event, then waits 30 s.
//! - `grandchild <marker>`: creates `<marker>.started`, then writes the marker if it is
//!   still alive 10 s later (Go waits 3 s; longer, so a slow machine can't write it
//!   before the cancel lands).
//!
//! It only ever writes the marker file it is given.

use std::io::{self, Read as _, Write as _};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::Duration;

use orchestra::gojson::{self, Value};

/// How long the grandchild waits before it writes its marker.
const GRANDCHILD_DELAY: Duration = Duration::from_secs(10);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map_or("", String::as_str);
    match arg(0) {
        "replay" => {
            let data = match std::fs::read(arg(1)) {
                Ok(data) => data,
                Err(err) => {
                    eprintln!("{err}");
                    return ExitCode::from(2);
                }
            };
            let _ = io::stdout().write_all(&data);
            let _ = io::stdout().flush();
            eprintln!("fake stderr line");
            // Go's strconv.Atoi with the error ignored: 0 when it is not a number.
            ExitCode::from(arg(2).parse::<u8>().unwrap_or(0))
        }
        "echo" => {
            let mut stdin = Vec::new();
            let _ = io::stdin().read_to_end(&mut stdin);
            let item = Value::Object(
                [
                    ("type".to_owned(), Value::String("agent_message".to_owned())),
                    (
                        "text".to_owned(),
                        Value::String(String::from_utf8_lossy(&stdin).into_owned()),
                    ),
                ]
                .into(),
            );
            let line = Value::Object(
                [
                    (
                        "type".to_owned(),
                        Value::String("item.completed".to_owned()),
                    ),
                    ("item".to_owned(), item),
                ]
                .into(),
            );
            let mut out = String::new();
            if gojson::encode_compact(&line, true, &mut out).is_err() {
                return ExitCode::from(2);
            }
            println!("{out}");
            ExitCode::SUCCESS
        }
        "hang" => {
            let Ok(exe) = std::env::current_exe() else {
                return ExitCode::from(2);
            };
            // Like Go's, the grandchild gets no output handles, so it doesn't hold the
            // player's pipes open; on Windows Rust would hand it copies of ours.
            if let Err(err) = orchestra_platform::process::stop_inheriting_std_handles() {
                eprintln!("grandchild failed: {err}");
                return ExitCode::from(2);
            }
            let child = Command::new(exe)
                .args(["grandchild", arg(1)])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            if let Err(err) = child {
                eprintln!("grandchild failed: {err}");
                return ExitCode::from(2);
            }
            println!(r#"{{"type":"thread.started","thread_id":"hang"}}"#);
            let _ = io::stdout().flush();
            thread::sleep(Duration::from_secs(30));
            ExitCode::SUCCESS
        }
        "grandchild" => {
            let _ = std::fs::write(format!("{}.started", arg(1)), "started");
            thread::sleep(GRANDCHILD_DELAY);
            let _ = std::fs::write(arg(1), "alive");
            ExitCode::SUCCESS
        }
        _ => ExitCode::from(2),
    }
}
