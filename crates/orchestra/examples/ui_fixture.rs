//! The offline server the browser tests (`web/e2e`) run against: the real Rust app server and
//! embedded UI with made-up agents and a throwaway project. It is the Rust match for
//! `internal/app/uifixture` (Go), which the tests start unless `ORCHESTRA_E2E_FIXTURE` names
//! this program. As an example, it is never built into a release.
//!
//! It prints one `ORCHESTRA_E2E_READY` line with a one-use address. For each line `link` on stdin
//! it prints another one (`ORCHESTRA_E2E_LINK`), because they last a minute at most and the tests
//! take longer. It stops at any other line, or when stdin closes. What the server logs goes to stderr, which the tests
//! treat as a failure.
//!
//! It starts itself again with the environment that Go's fixture gives itself: a made-up `gh`
//! first on `PATH`, and a fixed Git identity. Changing it in place would need unsafe code.

use std::collections::BTreeMap;
use std::error::Error;
use std::io::{self, BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::{Arc, Mutex, PoisonError};

use orchestra::app::server::{Running, reserve_listener, start};
use orchestra::app::{App, AppConfig, BOOTSTRAP_TTL, PlayerHealth, Web};
use orchestra::gojson::{self, Value};
use orchestra::players::offer::OfferedModel;
use orchestra::players::{
    self, CleanupError, Context, Emit, Event, Image, ImageSender, PermissionError, Player,
    SendError,
};
use orchestra::store::{Session, Store};

type Failure = Box<dyn Error>;

/// Set in the second process: the folder that holds everything.
const ROOT: &str = "ORCHESTRA_E2E_ROOT";
fn main() -> ExitCode {
    let done = match std::env::var_os(ROOT) {
        Some(root) => serve(Path::new(&root)).map(|()| 0),
        None => with_environment(),
    };
    match done {
        Ok(0) => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(err) => {
            let _ = writeln!(io::stderr(), "ui_fixture: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Runs this program again with the tests' environment, then removes its folder.
fn with_environment() -> Result<i32, Failure> {
    let now = std::time::UNIX_EPOCH.elapsed()?.as_nanos();
    let name = format!("orchestra-ui-test-{}-{now}", std::process::id());
    let root = std::env::temp_dir().join(name);
    std::fs::create_dir(&root)?;
    let ran = fake_gh(&root.join("bin")).and_then(|path| {
        let status = Command::new(std::env::current_exe()?)
            .env(ROOT, &root)
            .env("PATH", path)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .status()?;
        Ok(status.code().unwrap_or(1))
    });
    // Unless the second process did it. Errors are ignored as in Go.
    let _ = std::fs::remove_dir_all(&root);
    ran
}

/// Makes a `gh` that opens no pull request but answers like one, and returns a `PATH` that has
/// it first.
fn fake_gh(bin: &Path) -> Result<std::ffi::OsString, Failure> {
    std::fs::create_dir(bin)?;
    if cfg!(windows) {
        let script = "@echo off\r\necho https://example.invalid/pull/1\r\n";
        std::fs::write(bin.join("gh.cmd"), script)?;
    } else {
        let script = bin.join("gh");
        std::fs::write(&script, "#!/bin/sh\necho https://example.invalid/pull/1\n")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let folders = std::iter::once(bin.to_owned()).chain(std::env::split_paths(&path));
    Ok(std::env::join_paths(folders)?)
}

fn git(project: &Path, args: &[&str]) -> Result<(), String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(project)
        .args(args)
        .output()
        .map_err(|err| format!("git {args:?}: {err}"))?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    Err(format!("git {args:?}: {}: {said}", out.status))
}

fn serve(root: &Path) -> Result<(), Failure> {
    let project = root.join("Sample project");
    std::fs::create_dir(&project)?;
    std::fs::write(project.join("greeting.py"), "print(\"hello\")\n")?;
    git(&project, &["init"])?;
    git(&project, &["add", "greeting.py"])?;
    git(&project, &["commit", "-m", "fixture"])?;
    let project = project
        .to_str()
        .ok_or("the temporary folder's name is not Unicode")?
        .to_owned();

    let store = Store::open(&root.join("data"))?;
    let listener = reserve_listener()?;
    let port = listener.local_addr()?.port();
    let picked = project.clone();
    let app = App::new(AppConfig {
        store,
        port,
        token: String::new(),
        player_health: Some(Arc::new(player_health)),
        models: Some(Arc::new(|| {
            let model = |id: &str, name: &str| object([("id", text(id)), ("name", text(name))]);
            Ok(Some(vec![
                model("fixture-small", "Small offline model"),
                model("fixture-large", "Large offline model"),
            ]))
        })),
        agent_options: Some(Arc::new(|player, _folder, _stop| offered(player))),
        key_present: Some(Arc::new(|| false)),
        folder_picker: Some(Arc::new(move || Ok(picked.clone()))),
        web: Some(Web::embedded()),
        log: Some(Arc::new(|line| {
            let _ = writeln!(io::stderr(), "{line}");
        })),
        factory: Some(Arc::new(|session: &Session, cwd: &str| {
            Ok(player_for(session, cwd))
        })),
    })?;
    let running = start(listener, app)?;
    let ready = ready_line(&running, &project)?;
    writeln!(io::stdout(), "ORCHESTRA_E2E_READY {ready}")?;

    for line in io::stdin().lock().lines() {
        if line? != "link" {
            break;
        }
        writeln!(io::stdout(), "ORCHESTRA_E2E_LINK {}", link(&running)?)?;
    }
    let stopped = running.stop();
    // Here too: the first process may have been killed.
    let _ = std::fs::remove_dir_all(root);
    Ok(stopped?)
}

/// A one-use address of the page.
fn link(running: &Running) -> Result<String, Failure> {
    let nonce = running.app().bootstrap().issue(BOOTSTRAP_TTL)?;
    Ok(format!("{}/#bootstrap={nonce}", running.origin()))
}

fn ready_line(running: &Running, project: &str) -> Result<String, Failure> {
    let line = BTreeMap::from([
        ("project".to_owned(), text(project)),
        ("url".to_owned(), Value::String(link(running)?)),
    ]);
    let mut json = String::new();
    gojson::encode(&Value::Object(line), &mut json).map_err(|err| err.to_string())?;
    Ok(json)
}

fn player_health() -> Vec<PlayerHealth> {
    let fixture = Some("fixture".to_owned());
    vec![
        PlayerHealth {
            id: "codex".to_owned(),
            name: "Codex (offline test)".to_owned(),
            path: fixture.clone(),
            version: fixture,
            logged_in: Some(true),
            ..PlayerHealth::default()
        },
        PlayerHealth {
            id: "openrouter".to_owned(),
            name: "OpenRouter".to_owned(),
            logged_in: Some(false),
            fix: Some("Configure a key privately in a terminal".to_owned()),
            ..PlayerHealth::default()
        },
    ]
}

/// What the made-up agents offer. OpenRouter's models are the ones above.
fn offered(player: &str) -> Result<Vec<OfferedModel>, String> {
    let model = |id: &str, name: &str, about: &str, efforts: &[&str]| OfferedModel {
        id: id.to_owned(),
        name: name.to_owned(),
        about: about.to_owned(),
        efforts: efforts.iter().map(|effort| (*effort).to_owned()).collect(),
        ..OfferedModel::default()
    };
    match player {
        "codex" => Ok(vec![
            OfferedModel {
                default: true,
                ..model(
                    "fixture-small",
                    "Fixture Small",
                    "Quick, for small changes",
                    &["low", "high"],
                )
            },
            OfferedModel {
                default_effort: Some("medium".to_owned()),
                ..model(
                    "fixture-large",
                    "Fixture Large",
                    "Slower, for hard problems",
                    &["low", "medium", "high"],
                )
            },
        ]),
        "claude" => Ok(vec![
            OfferedModel {
                default: true,
                ..model(
                    "default",
                    "Default (recommended)",
                    "Fixture 5 · For everyday tasks",
                    &["low", "medium", "high", "max"],
                )
            },
            model(
                "fixture-mini",
                "Fixture Mini",
                "Fastest for quick answers",
                &[],
            ),
        ]),
        _ => Err("The offline test has no Antigravity to ask. Type a model instead.".to_owned()),
    }
}

fn player_for(session: &Session, cwd: &str) -> Box<dyn Player> {
    let cwd = PathBuf::from(cwd);
    match session.player.as_str() {
        id @ ("antigravity" | "claude") => Box::new(Automatic {
            id: id.to_owned(),
            cwd,
        }),
        _ => Box::new(Asking {
            session: session
                .backend_session_id
                .clone()
                .unwrap_or_else(|| "offline-test".to_owned()),
            cwd,
            pending: Mutex::default(),
        }),
    }
}

fn text(s: &str) -> Value {
    Value::String(s.to_owned())
}

fn object<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    Value::Object(map(pairs))
}

fn map<const N: usize>(pairs: [(&str, Value); N]) -> BTreeMap<String, Value> {
    pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

fn event<const N: usize>(kind: &str, pairs: [(&str, Value); N]) -> Event {
    Event::new(kind, map(pairs))
}

fn end_turn() -> Event {
    event(players::TURN_COMPLETED, [("stop_reason", text("end_turn"))])
}

fn write_greeting(cwd: &Path, greeting: &str, emit: Emit<'_>) -> Result<(), SendError> {
    std::fs::write(cwd.join("greeting.py"), format!("print(\"{greeting}\")\n"))
        .map_err(|err| SendError::Failed(err.to_string()))?;
    emit(event(
        players::FILE_CHANGED,
        [("path", text("greeting.py")), ("kind", text("update"))],
    ));
    Ok(())
}

/// Replays one scripted turn that asks permission to edit `greeting.py` (Go: `fakePlayer`).
struct Asking {
    session: String,
    cwd: PathBuf,
    pending: Mutex<Option<Pending>>,
}

/// The waiting question: its answer, and a context woken when the answer arrives.
#[derive(Clone)]
struct Pending {
    answer: Arc<Mutex<Option<bool>>>,
    wake: Context,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Player for Asking {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn session_id(&self) -> String {
        self.session.clone()
    }

    fn send(&self, ctx: &Context, _prompt: &str, emit: Emit<'_>) -> Result<(), SendError> {
        // As the real Codex: the files, without the edit itself (`codexapp/turn.rs`).
        let edit = object([("paths", Value::Array(vec![text("greeting.py")]))]);
        let say = |s: &str| event(players::TEXT_DELTA, [("text", text(s))]);
        emit(event(
            players::SESSION_STARTED,
            [
                ("backend_session_id", text(&self.session)),
                ("model", text("fixture-small")),
            ],
        ));
        emit(say(
            "This is an **offline acceptance test**. I will update `greeting.py` after your approval.",
        ));
        emit(event(
            players::TOOL_STARTED,
            [
                ("id", text("edit-1")),
                ("name", text("edit_file")),
                ("input", edit.clone()),
            ],
        ));
        let pending = Pending {
            answer: Arc::default(),
            wake: ctx.child(),
        };
        *lock(&self.pending) = Some(pending.clone());
        emit(event(
            players::PERMISSION_REQUESTED,
            [
                ("request_id", text("edit-request")),
                ("tool", text("edit_file")),
                ("input", edit),
                ("reason", text("Approve this test edit.")),
            ],
        ));
        pending.wake.wait();
        let allow = lock(&pending.answer).ok_or(SendError::Cancelled)?;
        let (output, after) = if allow {
            write_greeting(&self.cwd, "goodbye", &mut *emit)?;
            ("Updated greeting.py", "The file now prints `goodbye`.")
        } else {
            ("Edit denied", "No files changed.")
        };
        emit(event(
            players::TOOL_OUTPUT,
            [("id", text("edit-1")), ("chunk", text(output))],
        ));
        emit(event(
            players::TOOL_FINISHED,
            [("id", text("edit-1")), ("ok", Value::Bool(allow))],
        ));
        emit(say(after));
        emit(event(
            players::USAGE,
            [
                ("input_tokens", Value::Number(120.0)),
                ("output_tokens", Value::Number(32.0)),
                ("cost_usd", Value::Number(0.0)),
            ],
        ));
        emit(end_turn());
        Ok(())
    }

    fn answer_permission(&self, request_id: &str, allow: bool) -> Result<(), PermissionError> {
        let pending = lock(&self.pending).clone();
        let Some(pending) = pending.filter(|_| request_id == "edit-request") else {
            return Err(PermissionError::Write(
                "permission request is not pending".to_owned(),
            ));
        };
        lock(&pending.answer).get_or_insert(allow);
        pending.wake.cancel();
        Ok(())
    }

    fn cleanup(&self) -> Result<(), CleanupError> {
        Ok(())
    }
}

/// Edits without asking (as Antigravity, it plays a race entrant or relay implementer) or
/// reviews and approves (as Claude) (Go: `autoPlayer`). Asked to "Push to <address>",
/// Antigravity also points the project's remote there.
struct Automatic {
    id: String,
    cwd: PathBuf,
}

impl Player for Automatic {
    fn id(&self) -> &str {
        &self.id
    }

    fn session_id(&self) -> String {
        String::new()
    }

    fn send(&self, _ctx: &Context, prompt: &str, emit: Emit<'_>) -> Result<(), SendError> {
        let mut greeting = format!("hi from {}", self.id);
        if let Some(address) = prompt.strip_prefix("Push to ") {
            "hi from another address".clone_into(&mut greeting);
            git(&self.cwd, &["remote", "set-url", "origin", address]).map_err(SendError::Failed)?;
        }
        let said = if self.id == "claude" {
            "The change is correct.\nVERDICT: APPROVE"
        } else {
            write_greeting(&self.cwd, &greeting, &mut *emit)?;
            "Updated greeting.py."
        };
        emit(event(players::TEXT_DELTA, [("text", text(said))]));
        emit(end_turn());
        Ok(())
    }

    fn answer_permission(&self, _request_id: &str, _allow: bool) -> Result<(), PermissionError> {
        Ok(())
    }

    fn cleanup(&self) -> Result<(), CleanupError> {
        Ok(())
    }

    fn image_sender(&self) -> Option<&dyn ImageSender> {
        Some(self)
    }
}

/// The made-up Claude can look at images: it says how many it received.
impl ImageSender for Automatic {
    fn accepts_images(&self) -> bool {
        self.id == "claude"
    }

    fn send_with_images(
        &self,
        _ctx: &Context,
        _prompt: &str,
        images: &[Image],
        emit: Emit<'_>,
    ) -> Result<(), SendError> {
        let said = format!("I can see {} image(s).", images.len());
        emit(event(players::TEXT_DELTA, [("text", text(&said))]));
        emit(end_turn());
        Ok(())
    }
}
