//! A test tool that runs the file and shell tools API models use with the Rust code
//! (`orchestra::tools`). It is the Rust match for `tests/parity/tooltool` (Go): the
//! comparison suite (`tests/parity/tools_test.go`) runs both on the same calls. As an
//! example, it is never built into a release.
//!
//! ```text
//! tool_tool files <root>   one JSON call per stdin line, {"tool", "args", "scan_limit"?};
//!                          prints {"ok", "output", "path", "kind"} or {"error"} per line
//! tool_tool shell <root>   {"command", "timeout"?, "cancel": "start"|"output"|"",
//!                          "limit"?} per line; prints {"ok", "output", "live"} or
//!                          {"error", "canceled", "unconfirmed"}
//! tool_tool policy         {"mode", "tool"} per line; prints {"ask"} or {"error"}
//! tool_tool schemas        prints the tool schemas as JSON
//! ```
//!
//! The helper modes of Go's tool (`print`, `sleep`, ...) aren't here: the suite runs
//! them with the Go tool. Wrong arguments exit with 2, and other failures with 1.

use std::collections::BTreeMap;
use std::io::{self, BufRead as _, Write as _};
use std::process::ExitCode;

use orchestra::gojson::{self, Value};
use orchestra::tools::{self, Arg, Args, Cancel, FileTools, Shell, ToolResult};

/// Go's `tools.DefaultScanLimit`.
const DEFAULT_SCAN_LIMIT: usize = 10_000;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["files", root] => files(root),
        ["shell", root] => shell(root),
        ["policy"] => policy(),
        ["schemas"] => print_line(&Value::Array(tools::schemas())),
        _ => {
            eprintln!("usage: tool_tool files|shell|policy|schemas ...");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(1)
        }
    }
}

/// Prints `value` as Go's `json.Encoder` does: HTML-escaped, then a new line.
fn print_line(value: &Value) -> Result<(), String> {
    let mut text = String::new();
    gojson::encode_compact(value, true, &mut text).map_err(|e| e.to_string())?;
    text.push('\n');
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|e| e.to_string())
}

/// Calls `f` with each stdin line decoded like tool arguments and prints its answer
/// (Go: `lines`). Like `bufio.ScanLines`, a `\r` before the new line is dropped.
fn lines(mut f: impl FnMut(&Args) -> Value) -> Result<(), String> {
    for line in io::stdin().lock().split(b'\n') {
        let mut line = line.map_err(|e| e.to_string())?;
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        let call = match tools::decode(&line).map_err(|e| e.to_string())? {
            Arg::Object(members) => members,
            _ => return Err("json: cannot unmarshal into map".to_owned()),
        };
        print_line(&f(&call))?;
    }
    Ok(())
}

fn object(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect::<BTreeMap<_, _>>(),
    )
}

fn text(call: &Args, key: &str) -> String {
    match call.get(key) {
        Some(Arg::String(s)) => s.clone(),
        _ => String::new(),
    }
}

/// A `json.Number` field as Go's `Int64` reads it, or `None`.
fn number(call: &Args, key: &str) -> Option<i64> {
    match call.get(key) {
        Some(Arg::Number(n)) => n.parse().ok(),
        _ => None,
    }
}

fn error(message: String) -> Value {
    object(vec![("error", Value::String(message))])
}

fn files(root: &str) -> Result<(), String> {
    let mut ft = match FileTools::new(root, 0) {
        Ok(ft) => ft,
        Err(err) => return print_line(&error(err.to_string())),
    };
    lines(|call| {
        let name = text(call, "tool");
        let args = match call.get("args") {
            Some(Arg::Object(members)) => members.clone(),
            _ => Args::new(),
        };
        ft.scan_limit = number(call, "scan_limit")
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(DEFAULT_SCAN_LIMIT);
        match ft.execute(&name, &args) {
            Ok(r) => result(r),
            Err(err) => error(err.to_string()),
        }
    })
}

fn result(r: ToolResult) -> Value {
    object(vec![
        ("ok", Value::Bool(r.ok)),
        ("output", Value::String(r.output)),
        ("path", Value::String(r.path)),
        ("kind", Value::String(r.kind)),
    ])
}

fn shell(root: &str) -> Result<(), String> {
    let mut sh = Shell::new(root);
    lines(|call| {
        let command = text(call, "command");
        let mode = text(call, "cancel");
        sh.output_limit = number(call, "limit")
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(0);
        let cancel = Cancel::new();
        if mode == "start" {
            cancel.cancel();
        }
        let mut live = String::new();
        let outcome = sh.run(&cancel, &command, call.get("timeout"), &mut |chunk| {
            live.push_str(chunk);
            if mode == "output" {
                cancel.cancel();
            }
        });
        match outcome {
            Ok(r) => object(vec![
                ("ok", Value::Bool(r.ok)),
                ("output", Value::String(r.output)),
                ("live", Value::String(live)),
            ]),
            Err(err) => object(vec![
                ("error", Value::String(err.to_string())),
                ("canceled", Value::Bool(err.is_cancelled())),
                ("unconfirmed", Value::Bool(err.is_unconfirmed())),
            ]),
        }
    })
}

fn policy() -> Result<(), String> {
    lines(
        |call| match tools::needs_permission(&text(call, "mode"), &text(call, "tool")) {
            Ok(ask) => object(vec![("ask", Value::Bool(ask))]),
            Err(err) => error(err.to_string()),
        },
    )
}
