//! `doctor`, `chat` and `models` (Go: `cmdDoctor` and `cmdChat` in
//! `cmd/orchestra/backend.go` and `cmdModels` in `cmd/orchestra/openrouter_cmds.go`).

use std::sync::Arc;
use std::time::Duration;

use orchestra_platform::terminal;

use super::Io;
use super::args::Parsed;
use super::commands::stop_on_interrupt;
use crate::chat;
use crate::core::pyjson::{self, Value};
use crate::openrouter::json::{Object, go_dumps, go_v};
use crate::openrouter::{Client, HttpsTransport};
use crate::players::Context;
use crate::players::registry::{self, Health};
use crate::tools::Arg;

/// The exit code when the catalog couldn't be read.
const MODELS_FAILED_EXIT: i32 = 2;
/// How often the end of a request is noticed while Ctrl+C is waited for.
const POLL: Duration = Duration::from_millis(25);

pub(super) fn cmd_doctor(p: &Parsed, io: &mut Io<'_>) -> i32 {
    doctor(&registry::check_all(), p.flag("json"), io)
}

/// Prints what was found; 0 if any agent is ready, else 1.
fn doctor(results: &[Health], json: bool, io: &mut Io<'_>) -> i32 {
    let code = i32::from(!results.iter().any(Health::ready));
    if json {
        match pyjson::marshal_indent(&Value::Array(results.iter().map(row).collect())) {
            Ok(text) => {
                let _ = writeln!(io.out, "{text}");
                return code;
            }
            Err(err) => {
                let _ = writeln!(io.err, "[FAILED] {err}");
                return 1;
            }
        }
    }
    for r in results {
        let state = match r.logged_in {
            _ if r.path.is_empty() => "not installed",
            Some(false) => "not logged in",
            None => "installed (login not checkable; run it once to sign in)",
            Some(true) => "ready",
        };
        let _ = writeln!(io.out, "{:<30} {state}", r.name);
        if !r.version.is_empty() {
            let _ = writeln!(io.out, "{:<30} {}", "", r.version);
        }
        if !r.fix.is_empty() {
            let _ = writeln!(io.out, "{:<30} fix: {}", "", r.fix);
        }
    }
    code
}

/// One agent with its keys in Python's order (Go: `doctorRow`).
fn row(r: &Health) -> Value {
    let optional = |s: &str| {
        if s.is_empty() {
            Value::Null
        } else {
            Value::String(s.to_owned())
        }
    };
    let members = [
        ("id", Value::String(r.id.clone())),
        ("name", Value::String(r.name.clone())),
        ("path", optional(&r.path)),
        ("version", optional(&r.version)),
        ("logged_in", r.logged_in.map_or(Value::Null, Value::Bool)),
        ("fix", optional(&r.fix)),
        ("ready", Value::Bool(r.ready())),
    ];
    Value::Object(members.map(|(key, value)| (key.to_owned(), value)).into())
}

/// Talks to an agent on this process's own stdin, stdout and stderr: a turn's threads write
/// there too, so `io`'s writers can't be used.
pub(super) fn cmd_chat(p: &Parsed) -> i32 {
    let (stdin, out) = (std::io::stdin(), std::io::stdout());
    let json = p.flag("json");
    let color = !json
        && terminal::is_terminal(&out)
        && std::env::var_os("NO_COLOR").is_none_or(|set| set.is_empty());
    if color {
        terminal::enable_colors(&out);
    }
    let opts = chat::Options {
        agent: p.str("agent").to_owned(),
        prompt: (!p.positional.is_empty()).then(|| p.positional.join(" ")),
        cwd: p.str("cwd").to_owned(),
        model: p.str("model").to_owned(),
        permission: p.str("permission").to_owned(),
        resume: p.str("resume").to_owned(),
        json,
        color,
        interactive: terminal::is_terminal(&stdin),
        ..chat::Options::default()
    };
    let err_out = Box::new(std::io::stderr());
    chat::run(opts, Box::new(stdin), Box::new(out), err_out, |inbox| {
        crate::interrupt::on_end(move |ending| inbox.signal(ending))
    })
}

pub(super) fn cmd_models(p: &Parsed, io: &mut Io<'_>) -> i32 {
    stop_on_interrupt(io);
    let client = Client::new(Arc::new(HttpsTransport::new()));
    models(&client, p.flag("json"), io)
}

/// Lists the models that support tools. Giving `io.stop` ends the request.
fn models(client: &Client, json: bool, io: &mut Io<'_>) -> i32 {
    let models = match list(client, io) {
        Ok(models) => models,
        Err(err) => {
            let _ = writeln!(io.err, "{err}");
            return MODELS_FAILED_EXIT;
        }
    };
    if json {
        let models = Arg::Array(models.into_iter().map(Arg::Object).collect());
        let _ = writeln!(io.out, "{}", go_dumps(&models));
        return 0;
    }
    for m in &models {
        let id = m.get("id").map(go_v).unwrap_or_default(); // always a string
        let context = match m.get("context_length") {
            None | Some(Arg::Null) => "?".to_owned(),
            Some(length) => go_v(length),
        };
        let _ = writeln!(io.out, "{id:<55} context: {context}");
    }
    0
}

fn list(client: &Client, io: &Io<'_>) -> Result<Vec<Object>, String> {
    let (ctx, done, stop) = (Context::new(), Context::new(), io.stop.clone());
    std::thread::scope(|scope| {
        let watch = || {
            while !done.is_cancelled() {
                if stop.wait(POLL) {
                    ctx.cancel();
                    return;
                }
            }
        };
        // Without it Ctrl+C, which is caught by now, would do nothing.
        std::thread::Builder::new()
            .spawn_scoped(scope, watch)
            .map_err(|err| format!("could not start a thread: {err}"))?;
        // Also after a panic: the scope waits for the thread.
        let _done = CancelOnDrop(&done);
        client.models(&ctx).map_err(|err| err.to_string())
    })
}

/// Cancels a context when it goes out of scope.
struct CancelOnDrop<'a>(&'a Context);

impl Drop for CancelOnDrop<'_> {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[cfg(test)]
#[path = "agents_tests.rs"]
mod tests;
