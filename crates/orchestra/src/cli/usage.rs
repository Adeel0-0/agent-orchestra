//! The command table, the program's usage text and the positional checks (Go:
//! `commands`, `usage` and `checkPositionals` in `cmd/orchestra/main.go`, and the
//! tables in `backend.go`, `packaging.go` and `openrouter_cmds.go`).

use std::io::Write;

use super::args::{FlagSpec, Kind, Parsed, UsageError};

/// What a command does once its arguments are parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// `status`.
    Status,
    /// `claim`.
    Claim,
    /// `release`.
    Release,
    /// `emit`.
    Emit,
    /// `listen`.
    Listen,
    /// `run`.
    Run,
    /// `start`.
    Start,
    /// `init`.
    Init,
    /// `serve`.
    Serve,
    /// `ui`.
    Ui,
    /// `doctor`.
    Doctor,
    /// `models`.
    Models,
    /// `openrouter-key`.
    OpenRouterKey,
    /// `shortcut`.
    Shortcut,
    /// `version`.
    Version,
    /// A command that parses like Go's but isn't ported yet.
    NotPorted,
}

/// One subcommand (Go: `command`).
#[derive(Clone, Copy, Debug)]
pub struct Command {
    /// The name typed after `orchestra`.
    pub name: &'static str,
    /// The one-line description in the usage text.
    pub help: &'static str,
    /// The usage line after `usage: orchestra `.
    pub usage: &'static str,
    /// Its flags.
    pub flags: &'static [FlagSpec],
    /// After this many positionals, the rest is passed through (`run`).
    pub stop_after: Option<usize>,
    /// What it does.
    pub action: Action,
}

const fn command(
    name: &'static str,
    help: &'static str,
    usage: &'static str,
    flags: &'static [FlagSpec],
    action: Action,
) -> Command {
    Command {
        name,
        help,
        usage,
        flags,
        stop_after: None,
        action,
    }
}

const JSON: FlagSpec = FlagSpec::new("json", Kind::Bool);
const FORCE: FlagSpec = FlagSpec::new("force", Kind::Bool);
const DATA_DIR: FlagSpec = FlagSpec::new("data-dir", Kind::String);

/// Every command, in Go's order: `main.go`'s, then `backendCommands`,
/// `packagingCommands` and `openRouterCommands`.
pub const COMMANDS: [Command; 16] = [
    command(
        "status",
        "Show current state and lock information",
        "status [--json]",
        &[JSON],
        Action::Status,
    ),
    command(
        "claim",
        "Claim writer lock for a task",
        "claim TASK_ID [--agent AGENT] [--scope SCOPE] [--lease LEASE] [--force]",
        &[
            FlagSpec::new("agent", Kind::String).default("agent"),
            FlagSpec::new("scope", Kind::String),
            FlagSpec::new("lease", Kind::Int).default("1800"),
            FORCE,
        ],
        Action::Claim,
    ),
    command(
        "release",
        "Release writer lock and request handoff",
        "release [--agent AGENT] [--status {complete,paused,failed}] [--summary SUMMARY] [--force]",
        &[
            FlagSpec::new("agent", Kind::String),
            FlagSpec::new("status", Kind::String)
                .default("complete")
                .choices(&["complete", "paused", "failed"]),
            FlagSpec::new("summary", Kind::String),
            FORCE,
        ],
        Action::Release,
    ),
    command(
        "emit",
        "Emit a custom event on the bus",
        "emit EVENT_TYPE [PAYLOAD] [--agent AGENT]",
        &[FlagSpec::new("agent", Kind::String).default("cli")],
        Action::Emit,
    ),
    command(
        "listen",
        "Stream incoming events live",
        "listen [--all]",
        &[FlagSpec::new("all", Kind::Bool)],
        Action::Listen,
    ),
    Command {
        stop_after: Some(1),
        ..command(
            "run",
            "Run a Python script through the orchestra runner",
            "run SCRIPT [ARGS ...]",
            &[],
            Action::Run,
        )
    },
    command(
        "start",
        "Start the autonomous orchestrator daemon",
        "start [--interval INTERVAL]",
        &[FlagSpec::new("interval", Kind::Float).default("2.0")],
        Action::Start,
    ),
    command(
        "init",
        "Create a starter orchestra.json configuration",
        "init [--force]",
        &[FORCE],
        Action::Init,
    ),
    command(
        "doctor",
        "Check which agent CLIs are installed and logged in",
        "doctor [--json]",
        &[JSON],
        Action::Doctor,
    ),
    command(
        "serve",
        "Start the protected local HTTP/WebSocket API (no UI)",
        "serve [--data-dir DATA_DIR]",
        &[DATA_DIR],
        Action::Serve,
    ),
    command(
        "ui",
        "Open the local agent workspace in your browser",
        "ui [--data-dir DATA_DIR] [--browser]",
        &[DATA_DIR, FlagSpec::new("browser", Kind::Bool)],
        Action::Ui,
    ),
    command(
        "chat",
        "Chat with an agent in a project folder",
        "chat [PROMPT ...] [--agent AGENT] [--model MODEL] [--permission {read-only,edit,full}] \
         [--cwd CWD] [--resume RESUME] [--json]",
        &[
            FlagSpec::new("agent", Kind::String)
                .short("a")
                .default("codex"),
            FlagSpec::new("model", Kind::String).short("m"),
            FlagSpec::new("permission", Kind::String)
                .short("p")
                .default("edit")
                .choices(&["read-only", "edit", "full"]),
            FlagSpec::new("cwd", Kind::String).short("C").default("."),
            FlagSpec::new("resume", Kind::String).short("r"),
            JSON,
        ],
        Action::NotPorted,
    ),
    command(
        "version",
        "Print the Orchestra version",
        "version",
        &[],
        Action::Version,
    ),
    command(
        "shortcut",
        "Add (or --remove) a Start menu / app launcher entry that opens the workspace",
        "shortcut [--remove]",
        &[FlagSpec::new("remove", Kind::Bool)],
        Action::Shortcut,
    ),
    command(
        "openrouter-key",
        "Save the OpenRouter key in the OS keyring (hidden terminal input)",
        "openrouter-key",
        &[],
        Action::OpenRouterKey,
    ),
    command(
        "models",
        "List OpenRouter models that support tools (public catalog; no key needed)",
        "models [--json]",
        &[JSON],
        Action::Models,
    ),
];

/// Writes the program's usage text (Go: `usage`). Write errors are ignored, as Go's
/// `fmt.Fprintf` results are.
pub fn usage(w: &mut dyn Write) {
    let names: Vec<&str> = COMMANDS.iter().map(|c| c.name).collect();
    let _ = writeln!(w, "usage: orchestra {{{}}} ...", names.join(","));
    let _ = writeln!(
        w,
        "\nAutonomous Multi-Agent Orchestration & IPC Event Bus (Go binary)\n\ncommands:"
    );
    for c in &COMMANDS {
        let _ = writeln!(w, "  {:<9} {}", c.name, c.help);
    }
}

/// Checks how many positionals a command got (Go: `checkPositionals`).
///
/// # Errors
///
/// [`UsageError`] with Go's text when a required positional is missing or there are
/// too many.
pub fn check_positionals(name: &str, p: &Parsed) -> Result<(), UsageError> {
    let n = p.positional.len();
    let extra = |from: usize| {
        Err(UsageError(format!(
            "unrecognized arguments: {}",
            p.positional[from..].join(" ")
        )))
    };
    match name {
        "claim" if n < 1 => Err(UsageError(
            "the following arguments are required: task_id".to_owned(),
        )),
        "claim" if n > 1 => extra(1),
        "emit" if n < 1 => Err(UsageError(
            "the following arguments are required: event_type".to_owned(),
        )),
        "emit" if n > 2 => extra(2),
        "run" if n < 1 => Err(UsageError(
            "the following arguments are required: script, args".to_owned(),
        )),
        // Any number of prompt words (nargs="*"); none means an interactive conversation.
        "claim" | "emit" | "run" | "chat" => Ok(()),
        _ if n > 0 => extra(0),
        _ => Ok(()),
    }
}
