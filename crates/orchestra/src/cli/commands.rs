//! The ported commands (Go: the `cmd*` functions in `cmd/orchestra/main.go` and
//! `packaging.go`), with Go's messages and exit codes: 0 success, 1 refused or failed.
//! Write errors are ignored, as Go ignores what `fmt.Fprintf` returns.

use std::fs;
use std::time::Duration;

use orchestra_platform::gopath::{self, Style};

use super::Io;
use super::agents;
use super::args::{Parsed, go_float_to_int, py_list};
use super::key;
use super::launch;
use super::shortcut;
use super::usage::{Action, Command};
use crate::core::bus::{EventBus, LockManager};
use crate::core::config::{self, Config, PathError, is_not_exist, json};
use crate::core::model::{self, Map};
use crate::core::pyjson;
use crate::daemon::{self, Daemon};
use crate::gojson;
use crate::runner::{Options, Runner};

/// Writes a line like Go's `fmt.Fprintf(w, "...\n")`, ignoring errors.
macro_rules! sayln {
    ($w:expr, $($arg:tt)*) => {{
        let _ = writeln!($w, $($arg)*);
    }};
}

/// Runs a parsed command.
pub fn dispatch(c: &Command, p: &Parsed, io: &mut Io<'_>) -> i32 {
    match c.action {
        Action::Status => cmd_status(p, io),
        Action::Claim => cmd_claim(p, io),
        Action::Release => cmd_release(p, io),
        Action::Emit => cmd_emit(p, io),
        Action::Listen => cmd_listen(p, io),
        Action::Run => cmd_run(p, io),
        Action::Start => cmd_start(p, io),
        Action::Init => cmd_init(p, io),
        Action::Serve => launch::cmd_serve(p, io),
        Action::Ui => launch::cmd_ui(p, io),
        Action::Doctor => agents::cmd_doctor(p, io),
        Action::Models => agents::cmd_models(p, io),
        Action::OpenRouterKey => key::cmd_openrouter_key(io),
        Action::Shortcut => shortcut::cmd_shortcut(p, io),
        Action::Version => {
            sayln!(io.out, "{}", version_string());
            0
        }
        Action::Chat => agents::cmd_chat(p),
    }
}

/// Loads `orchestra.json` from the current folder (Go: `loadConfig`). A config problem
/// is exit 1 with a message, not Python's exit 2.
fn load_config(io: &mut Io<'_>) -> Option<Config> {
    match config::load("") {
        Ok(cfg) => Some(cfg),
        Err(err) => {
            sayln!(io.err, "[FAILED] Invalid configuration: {err}");
            None
        }
    }
}

/// Go: `orchestraDir`.
fn orchestra_dir(cfg: &Config) -> String {
    gopath::join(Style::NATIVE, &cfg.workspace_root, &cfg.orchestra_dir)
}

/// Opens the lock, then the event log (Go: `openBus`).
fn open_bus(cfg: &Config, io: &mut Io<'_>) -> Option<(LockManager, EventBus)> {
    let dir = orchestra_dir(cfg);
    let opened = LockManager::new(&dir).and_then(|locks| Ok((locks, EventBus::new(&dir)?)));
    match opened {
        Ok(opened) => Some(opened),
        Err(err) => {
            sayln!(io.err, "[FAILED] {err}");
            None
        }
    }
}

/// `True` or `False`, as Python's f-strings print a bool (Go: `pyBool`).
fn py_bool(b: bool) -> &'static str {
    if b { "True" } else { "False" }
}

/// A lock field as Python prints it, `None` when missing (Go: `pyVal`).
fn py_val(m: &Map, key: &str) -> String {
    model::py_str(m, key, "None")
}

fn cmd_status(p: &Parsed, io: &mut Io<'_>) -> i32 {
    let Some(cfg) = load_config(io) else {
        return 1;
    };
    let st = match Daemon::new(cfg) {
        Ok(d) => d.get_status(),
        Err(err) => {
            sayln!(io.err, "[FAILED] {err}");
            return 1;
        }
    };
    if p.flag("json") {
        match pyjson::marshal_indent(&st.to_value()) {
            Ok(text) => sayln!(io.out, "{text}"),
            Err(err) => {
                sayln!(io.err, "[FAILED] {err}");
                return 1;
            }
        }
        return 0;
    }
    let out = &mut *io.out;
    sayln!(out, "=== AGENT ORCHESTRA STATUS ===");
    sayln!(out, "State:        {}", st.state);
    sayln!(out, "Is Locked:    {}", py_bool(st.is_locked));
    if let Some(lock) = &st.active_lock {
        sayln!(out, "  Task:       {}", py_val(lock, "task_id"));
        sayln!(out, "  Agent:      {}", py_val(lock, "agent_id"));
        sayln!(out, "  Scope:      {}", py_val(lock, "scope"));
    }
    if let Some(git) = &st.git {
        sayln!(out, "Git Branch:   {} (HEAD: {})", git.branch, git.head_sha);
        sayln!(
            out,
            "Git Clean:    {} ({} changed files)",
            py_bool(git.is_clean),
            git.changed_count
        );
    }
    if let Some(evt) = &st.latest_event {
        sayln!(
            out,
            "Latest Event: {} by {}",
            evt.event_type,
            evt.source_agent
        );
    }
    0
}

fn cmd_claim(p: &Parsed, io: &mut Io<'_>) -> i32 {
    let Some(cfg) = load_config(io) else {
        return 1;
    };
    let Some((locks, bus)) = open_bus(&cfg, io) else {
        return 1;
    };
    let (task, agent) = (&p.positional[0], p.str("agent"));
    // Go: int(p.num("lease")), with Go's conversion of a float too large for an int.
    let lease = go_float_to_int(p.num("lease"));
    match daemon::claim(
        &locks,
        &bus,
        task,
        agent,
        p.str("scope"),
        lease,
        p.flag("force"),
    ) {
        Err(err) => {
            sayln!(io.err, "[FAILED] {err}");
            1
        }
        Ok(false) => {
            let (holder, hold_task) = locks.current_lock().map_or_else(
                || ("unknown".to_owned(), "unknown".to_owned()),
                |lock| (py_val(&lock, "agent_id"), py_val(&lock, "task_id")),
            );
            sayln!(
                io.err,
                "[FAILED] Cannot acquire lock: held by agent '{holder}' for task '{hold_task}'. Use --force to override."
            );
            1
        }
        Ok(true) => {
            sayln!(
                io.out,
                "[OK] Agent '{agent}' claimed writer lock for task '{task}'."
            );
            0
        }
    }
}

fn cmd_release(p: &Parsed, io: &mut Io<'_>) -> i32 {
    let Some(cfg) = load_config(io) else {
        return 1;
    };
    let Some((locks, bus)) = open_bus(&cfg, io) else {
        return 1;
    };
    let agent = p.str("agent");
    let res = match daemon::release(
        &locks,
        &bus,
        agent,
        p.str("status"),
        p.str("summary"),
        p.flag("force"),
        Some(&mut daemon::new_git(&cfg)),
    ) {
        Ok(res) => res,
        Err(err) => {
            sayln!(io.err, "[FAILED] {err}");
            return 1;
        }
    };
    if !res.released {
        let none_if_empty = |s: &str| {
            if s.is_empty() {
                "None".to_owned()
            } else {
                s.to_owned()
            }
        };
        sayln!(
            io.err,
            "[FAILED] Cannot release lock: held by '{}', not '{}'. Use --force to override.",
            none_if_empty(&res.holding_agent),
            none_if_empty(agent)
        );
        return 1;
    }
    sayln!(
        io.out,
        "[OK] Writer lock released for task '{}'. Event emitted.",
        res.task_id
    );
    if res.no_snapshot {
        sayln!(
            io.err,
            "[WARN] Could not record the work tree; the daemon will not publish this handoff."
        );
    }
    0
}

/// Reads an `emit` payload as Go's `json.Unmarshal` into `any` does, with Go's error
/// texts, and requires an object.
fn parse_payload(text: &str) -> Result<Map, String> {
    let bytes = text.as_bytes();
    json::check_syntax(bytes)?;
    json::check_numbers(bytes)?;
    gojson::decode(bytes)
        .map_err(|err| err.to_string())?
        .into_object()
        .ok_or_else(|| "payload must be a JSON object".to_owned())
}

fn cmd_emit(p: &Parsed, io: &mut Io<'_>) -> i32 {
    let Some(cfg) = load_config(io) else {
        return 1;
    };
    let Some((_, bus)) = open_bus(&cfg, io) else {
        return 1;
    };
    let mut payload = Map::new();
    if let Some(text) = p.positional.get(1)
        && !text.is_empty()
    {
        match parse_payload(text) {
            Ok(object) => payload = object,
            Err(msg) => {
                sayln!(io.err, "[FAILED] Invalid JSON payload: {msg}");
                return 1;
            }
        }
    }
    match bus.emit(&p.positional[0], p.str("agent"), payload) {
        Ok(evt) => {
            sayln!(
                io.out,
                "[OK] Emitted event {} ({})",
                evt.event_id,
                evt.event_type
            );
            0
        }
        Err(err) => {
            sayln!(io.err, "[FAILED] {err}");
            1
        }
    }
}

/// How often `listen` reads the log (Go: 500 ms).
const LISTEN_POLL: Duration = Duration::from_millis(500);

fn cmd_listen(p: &Parsed, io: &mut Io<'_>) -> i32 {
    let Some(cfg) = load_config(io) else {
        return 1;
    };
    let Some((_, bus)) = open_bus(&cfg, io) else {
        return 1;
    };
    // Go does this just after the line; before it, Ctrl+C works as soon as the line shows.
    stop_on_interrupt(io);
    sayln!(
        io.out,
        "[LISTEN] Listening to Agent Orchestra event bus (Ctrl+C to stop)..."
    );
    let out = &mut *io.out;
    let streamed = bus.stream(&io.stop, LISTEN_POLL, p.flag("all"), |evt| {
        // Go ignores the encoder's error and then prints nothing for the payload.
        let payload = pyjson::marshal(&pyjson::Value::from(&gojson::Value::Object(evt.payload)))
            .unwrap_or_default();
        sayln!(
            out,
            "[{}] ({}) -> {payload}",
            evt.event_type,
            evt.source_agent
        );
        let _ = out.flush();
    });
    if let Err(err) = streamed {
        sayln!(io.err, "[FAILED] {err}");
        return 1;
    }
    sayln!(io.out, "\nStopped.");
    0
}

fn cmd_run(p: &Parsed, io: &mut Io<'_>) -> i32 {
    let Some(cfg) = load_config(io) else {
        return 1;
    };
    let script = &p.positional[0];
    sayln!(io.out, "[RUN] Running script: {script}...");
    let _ = io.out.flush();
    let res = Runner::new(&cfg.workspace_root).run_script(
        script,
        &p.positional[1..],
        &Options::default(),
    );
    let stdout = res.stdout.trim();
    if !stdout.is_empty() {
        sayln!(io.out, "{stdout}");
    }
    let stderr = res.stderr.trim();
    if !stderr.is_empty() {
        sayln!(io.err, "{stderr}");
    }
    if res.cleanup.is_some() && res.exit_code == 0 {
        return 1; // something the script started may still be running
    }
    exit_code(res.exit_code)
}

/// Go's `os.Exit(int)`: Windows keeps the low 32 bits (`uint32(code)`), and Linux and
/// macOS the low 8, which the low 32 bits also keep.
fn exit_code(code: i64) -> i32 {
    code as i32
}

/// Go's `time.Duration(seconds * float64(time.Second))`, as `time.After` uses it: Go
/// converts with `int64(float64)` (see [`go_float_to_int`]), and a wait of zero or less
/// ends at once, so anything not positive is zero here. Never panics.
pub fn interval(seconds: f64) -> Duration {
    let nanos = go_float_to_int(seconds * 1e9);
    u64::try_from(nanos).map_or(Duration::ZERO, Duration::from_nanos)
}

fn cmd_start(p: &Parsed, io: &mut Io<'_>) -> i32 {
    let Some(cfg) = load_config(io) else {
        return 1;
    };
    start_daemon(&cfg, interval(p.num("interval")), io)
}

/// Starts the conductor until `io.stop` is given (Go: the rest of `cmdStart`: `daemon.New`,
/// `[FAILED] <err>` and 1 if that fails, then
/// `[ORCHESTRA] Agent Orchestra Conductor started (watching <py_list(watch_paths)>)...`
/// on `io.out`, then `d.Start(ctx, interval)`, with `[FAILED] <err>` and 1 if it fails,
/// else 0 with nothing more printed).
pub fn start_daemon(cfg: &Config, interval: Duration, io: &mut Io<'_>) -> i32 {
    let mut d = match Daemon::new(cfg.clone()) {
        Ok(d) => d,
        Err(err) => {
            sayln!(io.err, "[FAILED] {err}");
            return 1;
        }
    };
    stop_on_end(io); // before the line, as in `listen`
    sayln!(
        io.out,
        "[ORCHESTRA] Agent Orchestra Conductor started (watching {})...",
        py_list(cfg.watch_paths.as_deref().unwrap_or_default())
    );
    if let Err(err) = d.start(&io.stop, interval) {
        sayln!(io.err, "[FAILED] {err}");
        return 1;
    }
    0
}

/// Makes Ctrl+C and Ctrl+Break give `io.stop` from now on, when `io.catch_interrupt` is
/// set (Go: `signal.NotifyContext(ctx, os.Interrupt)`). If it can't be installed, a
/// warning goes to `io.err` and Ctrl+C ends the program as before.
pub(super) fn stop_on_interrupt(io: &mut Io<'_>) {
    if !io.catch_interrupt {
        return;
    }
    let stop = io.stop.clone();
    if let Err(err) = crate::interrupt::on_interrupt(move || stop.stop()) {
        sayln!(
            io.err,
            "orchestra-rs: warning: Ctrl+C will end the program at once: {err}"
        );
    }
}

/// Makes Ctrl+C, a closed terminal, `kill` and Ctrl+\ give `io.stop` from now on, when
/// `io.catch_interrupt` is set (Go: `interrupt.Context`): the program must stop what it started
/// before it ends.
pub(super) fn stop_on_end(io: &mut Io<'_>) {
    if !io.catch_interrupt {
        return;
    }
    let stop = io.stop.clone();
    if let Err(err) = crate::interrupt::on_end(move |_| stop.stop()) {
        sayln!(
            io.err,
            "orchestra-rs: warning: Ctrl+C will end the program at once: {err}"
        );
    }
}

fn cmd_init(p: &Parsed, io: &mut Io<'_>) -> i32 {
    const TARGET: &str = "orchestra.json";
    match fs::metadata(TARGET) {
        Ok(_) if !p.flag("force") => {
            sayln!(
                io.out,
                "orchestra.json already exists. Use --force to overwrite."
            );
            return 1;
        }
        Err(err) if !is_not_exist(&err) => {
            sayln!(io.err, "[FAILED] {}", PathError::new("stat", TARGET, err));
            return 1;
        }
        _ => {}
    }
    if let Err(err) = config::save(&Config::default(), TARGET) {
        sayln!(io.err, "[FAILED] {err}");
        return 1;
    }
    sayln!(io.out, "[OK] Created orchestra.json with starter defaults.");
    0
}

/// `orchestra <version> (<os>/<arch>)` with Go's names for the system and processor (Go:
/// `versionString`). The version is `ORCHESTRA_VERSION` when the build sets it (Go's
/// `-X main.version=...`), else `dev`.
pub fn version_string() -> String {
    let version = option_env!("ORCHESTRA_VERSION")
        .filter(|v| !v.is_empty())
        .unwrap_or("dev");
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "386",
        other => other,
    };
    format!("orchestra {version} ({os}/{arch})")
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;
