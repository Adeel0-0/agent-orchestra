//! `serve` and `ui` (Go: `cmdServe`, `cmdUI` and `appDependencies` in
//! `cmd/orchestra/backend.go`).

use std::io::Write as _;
use std::sync::Arc;

use super::Io;
use super::args::Parsed;
use super::commands::stop_on_interrupt;
use crate::app::Web;
use crate::app::launcher::{self, LaunchConfig, LaunchError};
use crate::gojson::Value;
use crate::openrouter::{self, Client, HttpsTransport};
use crate::players::{Context, registry};

/// The exit code when the server couldn't run (Go: `launchFailed`).
const LAUNCH_FAILED_EXIT: i32 = 2;

/// What the server needs from the rest of the program (Go: `appDependencies`). The
/// OpenRouter key itself is never handed to the server, only whether there is one.
fn dependencies(p: &Parsed, web: Option<Web>) -> LaunchConfig {
    LaunchConfig {
        data_dir: p.str("data-dir").to_owned(),
        factory: Some(Arc::new(|session, cwd| {
            registry::player_for_session(session, cwd).map_err(Into::into)
        })),
        player_health: Some(Arc::new(registry::player_health)),
        models: Some(Arc::new(|| {
            // A client serves one request at a time, so each call gets its own; the
            // catalog is cached for all of them.
            let client = Client::new(Arc::new(HttpsTransport::new()));
            let models = client.models(&Context::new())?;
            let maps = models.iter().map(openrouter::json::object_to_map);
            Ok(Some(maps.map(Value::Object).collect()))
        })),
        key_present: Some(Arc::new(|| openrouter::health().logged_in == Some(true))),
        web,
        log: Some(Arc::new(|line| {
            let _ = writeln!(std::io::stderr(), "{line}");
        })),
        open_browser: None,
    }
}

pub(super) fn cmd_serve(p: &Parsed, io: &mut Io<'_>) -> i32 {
    stop_on_interrupt(io);
    let served = launcher::serve(dependencies(p, None), &io.stop, io.out);
    exit(served, io)
}

pub(super) fn cmd_ui(p: &Parsed, io: &mut Io<'_>) -> i32 {
    stop_on_interrupt(io);
    let served = launcher::run_ui(dependencies(p, Some(Web::embedded())), &io.stop, io.out);
    exit(served, io)
}

fn exit(served: Result<(), LaunchError>, io: &mut Io<'_>) -> i32 {
    match served {
        Ok(()) => 0,
        Err(err) => {
            let _ = writeln!(io.err, "[FAILED] {err}");
            LAUNCH_FAILED_EXIT
        }
    }
}
