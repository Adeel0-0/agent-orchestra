//! The players that exist, and whether each one is installed and logged in on this
//! machine (Go: `internal/registry`).

use std::panic::resume_unwind;
use std::sync::{LazyLock, PoisonError, RwLock};
use std::thread;
use std::time::Duration;

use super::jsonvalues::{go_lower_char, truthy};
use super::{
    ANTIGRAVITY_DISPLAY_NAME, ANTIGRAVITY_EXECUTABLE, ANTIGRAVITY_ID, ANTIGRAVITY_INSTALL_HINT,
    ANTIGRAVITY_LOGIN_HINT, CLAUDE_DISPLAY_NAME, CLAUDE_EXECUTABLE, CLAUDE_ID, CLAUDE_INSTALL_HINT,
    CLAUDE_LOGIN_CHECK, CLAUDE_LOGIN_HINT, CODEX_DISPLAY_NAME, CODEX_EXECUTABLE, CODEX_ID,
    CODEX_INSTALL_HINT, CODEX_LOGIN_CHECK, CODEX_LOGIN_HINT, NewPlayerError, Options, Player,
    new_antigravity, new_claude, new_codex_player,
};
use crate::app::PlayerHealth;
use crate::gojson::{self, Value};
use crate::runner::{self, Command, RunResult, Runner};
use crate::store::Session;

/// Bounds `--version` and the login check (Go: `checkTimeout`).
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);

/// Constructs the player for one session; it validates the options before any health
/// check runs.
pub type NewFn = fn(Options) -> Result<Box<dyn Player>, NewPlayerError>;

/// One player: how to construct it and how to check it (Go: `Spec`).
#[derive(Clone, Debug)]
pub struct Spec {
    /// The id, such as `codex`.
    pub id: String,
    /// The name shown to users.
    pub display_name: String,
    /// Looked up on `PATH` by [`check`]; empty for players without a CLI.
    pub executable: String,
    /// How to install it.
    pub install_hint: String,
    /// How to log in.
    pub login_hint: String,
    /// A command whose exit code 0 means logged in (argv[0] is replaced by the resolved
    /// program). `None`: the CLI has no way to check.
    pub login_check: Option<Vec<String>>,
    /// Constructs the player.
    pub new: NewFn,
    /// When set, replaces the executable and login check (OpenRouter checks the keyring
    /// for a key instead).
    pub health: Option<fn() -> Health>,
}

/// What [`check`] found (Go: `Health`, Python's `PlayerHealth`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Health {
    /// The player id.
    pub id: String,
    /// Its display name.
    pub name: String,
    /// Where its program is; empty: not installed.
    pub path: String,
    /// Its version; empty: unknown.
    pub version: String,
    /// `None`: this CLI has no way to check.
    pub logged_in: Option<bool>,
    /// The command that would fix the first problem found; empty if none.
    pub fix: String,
}

fn optional(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_owned())
}

impl Health {
    /// Whether the player can run: installed, and not known to be logged out.
    #[must_use]
    pub fn ready(&self) -> bool {
        !self.path.is_empty() && self.logged_in.unwrap_or(true)
    }

    /// The JSON form, with `ready` (Go: `ToMap`).
    #[must_use]
    pub fn to_map(&self) -> super::Map {
        let nullable = |s: &str| {
            if s.is_empty() {
                Value::Null
            } else {
                Value::String(s.to_owned())
            }
        };
        super::data([
            ("id", Value::String(self.id.clone())),
            ("name", Value::String(self.name.clone())),
            ("path", nullable(&self.path)),
            ("version", nullable(&self.version)),
            ("logged_in", self.logged_in.map_or(Value::Null, Value::Bool)),
            ("fix", nullable(&self.fix)),
            ("ready", Value::Bool(self.ready())),
        ])
    }

    /// The app server's form (Go: `playerHealth` in `cmd/orchestra/backend.go`).
    #[must_use]
    pub fn to_app(&self) -> PlayerHealth {
        PlayerHealth {
            id: self.id.clone(),
            name: self.name.clone(),
            path: optional(&self.path),
            version: optional(&self.version),
            logged_in: self.logged_in,
            fix: optional(&self.fix),
        }
    }
}

fn spec(
    id: &str,
    name: &str,
    executable: &str,
    hints: [&str; 2],
    login_check: Option<&[&str]>,
    new: NewFn,
) -> Spec {
    Spec {
        id: id.to_owned(),
        display_name: name.to_owned(),
        executable: executable.to_owned(),
        install_hint: hints[0].to_owned(),
        login_hint: hints[1].to_owned(),
        login_check: login_check.map(|c| c.iter().map(|s| (*s).to_owned()).collect()),
        new,
        health: None,
    }
}

fn boxed_antigravity(o: Options) -> Result<Box<dyn Player>, NewPlayerError> {
    Ok(Box::new(new_antigravity(o)?))
}

fn boxed_claude(o: Options) -> Result<Box<dyn Player>, NewPlayerError> {
    Ok(Box::new(new_claude(o)?))
}

/// The players in Python's `PLAYERS` order (Go: `builtin`). OpenRouter is registered by
/// its own wiring (3C-4), last, as in Python.
fn builtin() -> Vec<Spec> {
    vec![
        // App server with live approvals; ORCHESTRA_CODEX_TRANSPORT=exec falls back.
        spec(
            CODEX_ID,
            CODEX_DISPLAY_NAME,
            CODEX_EXECUTABLE,
            [CODEX_INSTALL_HINT, CODEX_LOGIN_HINT],
            Some(&CODEX_LOGIN_CHECK),
            new_codex_player,
        ),
        spec(
            ANTIGRAVITY_ID,
            ANTIGRAVITY_DISPLAY_NAME,
            ANTIGRAVITY_EXECUTABLE,
            [ANTIGRAVITY_INSTALL_HINT, ANTIGRAVITY_LOGIN_HINT],
            None,
            boxed_antigravity,
        ),
        spec(
            CLAUDE_ID,
            CLAUDE_DISPLAY_NAME,
            CLAUDE_EXECUTABLE,
            [CLAUDE_INSTALL_HINT, CLAUDE_LOGIN_HINT],
            Some(&CLAUDE_LOGIN_CHECK),
            boxed_claude,
        ),
    ]
}

static SPECS: LazyLock<RwLock<Vec<Spec>>> = LazyLock::new(|| RwLock::new(builtin()));

/// Adds a player, or replaces one with the same id in its position (Go: `Register`).
pub fn register(new: Spec) {
    let mut specs = SPECS.write().unwrap_or_else(PoisonError::into_inner);
    match specs.iter_mut().find(|s| s.id == new.id) {
        Some(slot) => *slot = new,
        None => specs.push(new),
    }
}

/// Every registered player in order (Go: `All`).
#[must_use]
pub fn all() -> Vec<Spec> {
    SPECS.read().unwrap_or_else(PoisonError::into_inner).clone()
}

/// The registered ids in order (Go: `IDs`).
#[must_use]
pub fn ids() -> Vec<String> {
    all().into_iter().map(|s| s.id).collect()
}

/// The player with this id (Go: `Get`).
///
/// # Errors
///
/// [`NewPlayerError::Unknown`] with Go's message.
pub fn get(id: &str) -> Result<Spec, NewPlayerError> {
    all().into_iter().find(|s| s.id == id).ok_or_else(|| {
        NewPlayerError::Unknown(format!(
            "Unknown player '{id}'. Known: {}",
            ids().join(", ")
        ))
    })
}

/// Builds the player for an app session (Go: `playerFactory` in
/// `cmd/orchestra/backend.go`): CLI players resume from the saved backend session id;
/// OpenRouter resumes from its saved conversation instead.
///
/// # Errors
///
/// An unknown player, or the player's own option checks.
pub fn player_for_session(session: &Session, cwd: &str) -> Result<Box<dyn Player>, NewPlayerError> {
    let spec = get(&session.player)?;
    (spec.new)(options_for_session(session, cwd))
}

/// What the session's next turn is started with. It is read anew for every turn, so a
/// changed model, effort or access holds from there on.
fn options_for_session(session: &Session, cwd: &str) -> Options {
    let mut opts = Options {
        cwd: cwd.to_owned(),
        permission: session.permission.clone(),
        model: session.model.clone().unwrap_or_default(),
        effort: session.effort.clone().unwrap_or_default(),
        model_reset: session.model_changed && session.model.is_none(),
        effort_reset: session.effort_changed && session.effort.is_none(),
        session_id: String::new(),
    };
    if session.player != "openrouter"
        && let Some(id) = &session.backend_session_id
    {
        opts.session_id.clone_from(id);
    }
    opts
}

/// Whether the player is installed and logged in (Go: `Check`).
#[must_use]
pub fn check(spec: &Spec) -> Health {
    if let Some(health) = spec.health {
        return health();
    }
    let mut h = Health {
        id: spec.id.clone(),
        name: spec.display_name.clone(),
        ..Health::default()
    };
    let path = if spec.executable.is_empty() {
        None
    } else {
        orchestra_platform::find::resolve(&spec.executable)
    };
    let Some(path) = path else {
        h.fix.clone_from(&spec.install_hint);
        return h;
    };
    h.path = path.to_string_lossy().into_owned();
    h.version = version_line(&run(&h.path, &["--version".to_owned()]));
    let Some(login) = &spec.login_check else {
        return h;
    };
    let logged_in = logged_in(&run(&h.path, login.get(1..).unwrap_or_default()));
    h.logged_in = Some(logged_in);
    if !logged_in {
        h.fix.clone_from(&spec.login_hint);
    }
    h
}

/// Checks every registered player at the same time; the results are in order (Go:
/// `CheckAll`, which checked one after the other).
#[must_use]
pub fn check_all() -> Vec<Health> {
    check_each(&all())
}

fn check_each(specs: &[Spec]) -> Vec<Health> {
    thread::scope(|scope| {
        let checks: Vec<_> = specs
            .iter()
            .map(|spec| {
                let started = thread::Builder::new().spawn_scoped(scope, move || check(spec));
                (spec, started)
            })
            .collect();
        checks
            .into_iter()
            .map(|(spec, started)| match started {
                Ok(running) => running.join().unwrap_or_else(|panic| resume_unwind(panic)),
                Err(_) => check(spec), // no thread to be had: here, then
            })
            .collect()
    })
}

/// [`check_all`] in the app server's form (Go: `playerHealth`).
#[must_use]
pub fn player_health() -> Vec<PlayerHealth> {
    check_all().iter().map(Health::to_app).collect()
}

/// Runs the CLI directly (no shell; the arguments are fixed) with stdin closed, killing
/// its tree after [`CHECK_TIMEOUT`] (Go: `run`).
fn run(path: &str, args: &[String]) -> RunResult {
    let mut argv = vec![path.to_owned()];
    argv.extend(args.iter().cloned());
    let opts = runner::Options {
        timeout: CHECK_TIMEOUT,
        ..runner::Options::default()
    };
    Runner::new("").run(&Command::Args(argv), &opts)
}

/// Whether the process started and exited on its own (Go: `ran`).
fn ran(res: &RunResult) -> bool {
    res.exit_code != -1
}

/// The first line of stdout, or of stderr when stdout is empty (Go: `versionLine`).
pub(crate) fn version_line(res: &RunResult) -> String {
    if !ran(res) {
        return String::new();
    }
    let mut out = res.stdout.as_str();
    if out.is_empty() && res.cleanup.is_none() {
        // With a cleanup failure stderr ends with the runner's cleanup note.
        out = &res.stderr;
    }
    let out = super::mapper::go_trim(out);
    let first = out.split('\n').next().unwrap_or("");
    first.trim_end_matches('\r').to_owned()
}

/// Reads a login check's result (Go: `LoggedIn`): exit code 0, and either `claude auth
/// status`'s JSON `loggedIn` or no "not logged in" in the output.
#[must_use]
pub fn logged_in(res: &RunResult) -> bool {
    if !ran(res) || res.exit_code != 0 {
        return false;
    }
    if let Ok(data) = gojson::decode(res.stdout.as_bytes())
        && let Value::Object(obj) = &data
        && let Some(v) = obj.get("loggedIn")
    {
        return truthy(Some(v));
    }
    let lowered: String = format!("{}{}", res.stdout, res.stderr)
        .chars()
        .map(go_lower_char)
        .collect();
    !lowered.contains("not logged in")
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
