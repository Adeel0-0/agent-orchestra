//! `serve` and `ui` (Go: `cmdServe`, `cmdUI` and `appDependencies` in
//! `cmd/orchestra/backend.go`).

use std::io::Write as _;
use std::sync::Arc;

use orchestra_platform::dialog;

use super::Io;
use super::args::Parsed;
use super::commands::stop_on_end;
use crate::app::launcher::{self, LaunchConfig, LaunchError};
use crate::app::{FolderPicker, Web};
use crate::gojson::Value;
use crate::openrouter::{self, Client, HttpsTransport};
use crate::players::{Context, registry};

/// The exit code when the server couldn't run (Go: `launchFailed`).
const LAUNCH_FAILED_EXIT: i32 = 2;

/// What the server needs from the rest of the program (Go: `appDependencies`). The
/// OpenRouter key itself is never handed to the server, only whether there is one.
///
/// It also registers OpenRouter, which [`super::run`] has done already but a program with
/// its own window (`desktop/`) hasn't.
#[must_use]
pub fn dependencies(data_dir: &str, web: Option<Web>) -> LaunchConfig {
    openrouter::register();
    LaunchConfig {
        data_dir: data_dir.to_owned(),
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
        folder_picker: None,
        web,
        log: Some(Arc::new(|line| {
            let _ = writeln!(std::io::stderr(), "{line}");
        })),
        open_browser: None,
    }
}

pub(super) fn cmd_serve(p: &Parsed, io: &mut Io<'_>) -> i32 {
    stop_on_end(io);
    let served = launcher::serve(dependencies(p.str("data-dir"), None), &io.stop, io.out);
    exit(served, io)
}

pub(super) fn cmd_ui(p: &Parsed, io: &mut Io<'_>) -> i32 {
    stop_on_end(io);
    let served = launcher::run_ui(
        LaunchConfig {
            folder_picker: folder_window(),
            ..dependencies(p.str("data-dir"), Some(Web::embedded()))
        },
        &io.stop,
        io.out,
    );
    exit(served, io)
}

/// The system's folder window, which a browser can't open for the page. Not for `serve`: it has
/// no page, and whoever uses it may be a program.
fn folder_window() -> Option<FolderPicker> {
    dialog::can_pick_folder().then(|| -> FolderPicker {
        Arc::new(|| {
            let Some(folder) = dialog::pick_folder()? else {
                return Ok(String::new()); // closed without a choice
            };
            let name = folder.into_os_string().into_string();
            name.map_err(|_| "The folder's name is not valid Unicode".into())
        })
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Rust only: every agent is there for a program that doesn't go through `cli::run`.
    #[test]
    fn dependencies_bring_every_agent() {
        let _ = dependencies("", None);
        assert!(registry::ids().contains(&"openrouter".to_owned()));
    }
}
