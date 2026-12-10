//! A test tool that runs the Rust app server. It is the Rust match for
//! `tests/parity/apptool` (Go): the comparison suite (`tests/parity/app_test.go`)
//! sends the same raw HTTP requests to both. As an example, it is never built into a
//! release.
//!
//! ```text
//! app_tool <data-folder> ui|api [picker]
//! ```
//!
//! It reads the launch token from the first line of stdin (a made-up test token, never
//! a real one, and never a command argument), opens the store in `<data-folder>`, and
//! serves on a random 127.0.0.1 port. "ui" serves the embedded UI and the bootstrap
//! exchange; "api" serves the API only; "picker" adds a folder picker that answers
//! "/picked/folder". No OpenRouter key is ever reported.
//!
//! It prints "ready <port>", then four "nonce <n>" lines, and serves until stdin
//! closes. Errors go to stderr with exit code 1; wrong arguments exit with 2.
//!
//! Until then, each further stdin line is a command, answered with one stdout line,
//! so the suite can drive session event streams:
//!
//! ```text
//! publish <session-id> <json-object>   -> published <seq> | error <text>
//! flood <session-id> <count> <bytes>   -> flooded <last-seq> | error <text>
//! ```
//!
//! "flood" publishes `count` `text.delta` events whose text is `bytes` x's.

use std::collections::BTreeMap;
use std::io::{self, BufRead as _, Write as _};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use orchestra::app::server::{reserve_listener, start};
use orchestra::app::{App, AppConfig, BOOTSTRAP_TTL, Web};
use orchestra::gojson::{self, Value};
use orchestra::store::Store;

/// How many bootstrap nonces the tool prints.
const NONCES: usize = 4;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let valid = (2..=3).contains(&args.len())
        && !args[0].is_empty()
        && (args[1] == "ui" || args[1] == "api")
        && args.get(2).is_none_or(|a| a == "picker");
    if !valid {
        eprintln!("usage: app_tool <data-folder> ui|api [picker]");
        return ExitCode::from(2);
    }
    match run(Path::new(&args[0]), args[1] == "ui", args.len() == 3) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(1)
        }
    }
}

fn run(data: &Path, ui: bool, picker: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mut stdin = io::stdin().lock();
    let mut token = String::new();
    if stdin.read_line(&mut token)? == 0 {
        return Err("read token: EOF".into());
    }
    let token = token.trim_end_matches(['\r', '\n']).to_owned();
    let listener = reserve_listener()?;
    let port = listener.local_addr()?.port();
    let app = App::new(AppConfig {
        store: Store::open(data)?,
        port,
        token,
        key_present: Some(Arc::new(|| false)),
        folder_picker: if picker {
            Some(Arc::new(|| Ok("/picked/folder".to_owned())))
        } else {
            None
        },
        web: ui.then(Web::embedded),
        log: None,
    })?;
    let running = start(listener, app)?;
    let mut out = io::stdout().lock();
    writeln!(out, "ready {port}")?;
    for _ in 0..NONCES {
        writeln!(
            out,
            "nonce {}",
            running.app().bootstrap().issue(BOOTSTRAP_TTL)?
        )?;
    }
    out.flush()?;
    let served = commands(&mut stdin, &mut out, running.app());
    drop(out);
    let stopped = running.stop();
    served?;
    stopped?;
    Ok(())
}

/// Answers stdin commands until EOF.
fn commands(stdin: &mut impl io::BufRead, out: &mut impl io::Write, app: &App) -> io::Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = stdin.read_until(b'\n', &mut line)?;
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end_matches(['\r', '\n']);
        if !text.is_empty() {
            writeln!(out, "{}", command(app, text))?;
            out.flush()?;
        }
        if n == 0 || !line.ends_with(b"\n") {
            return Ok(());
        }
    }
}

/// One command's answer (Go's `command` in `tests/parity/apptool`).
fn command(app: &App, line: &str) -> String {
    let (name, rest) = line.split_once(' ').unwrap_or((line, ""));
    match name {
        "publish" => {
            let (sid, raw) = rest.split_once(' ').unwrap_or((rest, ""));
            let Some(event) = gojson::decode(raw.as_bytes())
                .ok()
                .and_then(Value::into_object)
            else {
                return "error the event must be a JSON object".to_owned();
            };
            match app.publish(sid, &event) {
                Ok(rec) => format!("published {}", rec.seq),
                Err(err) => format!("error {err}"),
            }
        }
        "flood" => flood(app, rest),
        _ => "error unknown command".to_owned(),
    }
}

fn flood(app: &App, rest: &str) -> String {
    const USAGE: &str = "error usage: flood <session-id> <count> <bytes>";
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let [sid, count, size] = fields[..] else {
        return USAGE.to_owned();
    };
    let (Ok(count), Ok(size)) = (count.parse::<i64>(), size.parse::<i64>()) else {
        return USAGE.to_owned();
    };
    let (Ok(size), true) = (usize::try_from(size), count >= 1) else {
        return USAGE.to_owned();
    };
    let event = BTreeMap::from([
        ("type".to_owned(), Value::String("text.delta".to_owned())),
        ("text".to_owned(), Value::String("x".repeat(size))),
    ]);
    let mut last = 0;
    for _ in 0..count {
        match app.publish(sid, &event) {
            Ok(rec) => last = rec.seq,
            Err(err) => return format!("error {err}"),
        }
    }
    format!("flooded {last}")
}
