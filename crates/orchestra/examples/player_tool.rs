//! Runs the agent CLI players with the real Rust code, for the comparison suite: the
//! Rust twin of `tests/parity/playertool` (see `tests/parity/players_test.go`). It is a
//! test tool, never part of a release.
//!
//! ```text
//! player_tool map <player> <fixture> <cwd> <exit> <stderr>
//! player_tool turn <player> <permission> <model> <session> <cwd> [cancel]
//! player_tool display   (a JSON array of Codex command lines on stdin)
//! ```
//!
//! Both print what the Go tool prints. The fake agent CLIs the players start are copies
//! of the Go tool, so both languages talk to the same fakes; this tool has no fake mode.
//! Wrong arguments exit with 2.

use std::io::Read as _;
use std::process::ExitCode;

use orchestra::gojson::{self, Value};
use orchestra::players::{
    AntigravityMapper, ClaudeMapper, CodexMapper, Context, Event, Map, Mapper, Options,
    PERMISSION_REQUESTED, SESSION_STARTED, TEXT_DELTA, display_command, registry,
};

fn print_event(e: &Event) {
    let mut line = String::new();
    match gojson::encode_compact(&Value::Object(e.to_map()), true, &mut line) {
        Ok(()) => println!("{line}"),
        Err(err) => println!("marshal: {err}"),
    }
}

fn new_mapper(player: &str, cwd: &str) -> Option<Box<dyn Mapper>> {
    match player {
        "claude" => Some(Box::new(ClaudeMapper::new(cwd))),
        "codex" => Some(Box::new(CodexMapper::new(cwd))),
        "antigravity" => Some(Box::new(AntigravityMapper::new(cwd))),
        _ => None,
    }
}

fn map_fixture(args: &[String]) -> ExitCode {
    let [player, fixture, cwd, exit, stderr] = args else {
        return ExitCode::from(2);
    };
    let (Some(mut m), Ok(code)) = (new_mapper(player, cwd), exit.parse::<i64>()) else {
        return ExitCode::from(2);
    };
    let data = match std::fs::read_to_string(fixture) {
        Ok(data) => data,
        Err(err) => {
            println!("error: {err}");
            return ExitCode::from(1);
        }
    };
    for line in data.split('\n').map(str::trim).filter(|l| !l.is_empty()) {
        // Go decodes into a map: `null` is an empty one, anything else not an object
        // is skipped.
        let Ok(value) = gojson::decode(line.as_bytes()) else {
            continue;
        };
        let events = match &value {
            Value::Object(obj) => m.feed(obj),
            Value::Null => m.feed(&Map::new()),
            _ => continue,
        };
        events.iter().for_each(print_event);
    }
    m.finish(code, stderr).iter().for_each(print_event);
    println!("session {}", m.session_id());
    ExitCode::SUCCESS
}

fn turn(args: &[String], cancel_at_start: bool) -> ExitCode {
    let [player, permission, model, session, cwd] = args else {
        return ExitCode::from(2);
    };
    let spec = match registry::get(player) {
        Ok(spec) => spec,
        Err(err) => {
            println!("error: {err}");
            return ExitCode::SUCCESS;
        }
    };
    let opts = Options {
        cwd: cwd.clone(),
        model: model.clone(),
        permission: permission.clone(),
        session_id: session.clone(),
    };
    let p = match (spec.new)(opts) {
        Ok(p) => p,
        Err(err) => {
            println!("error: {err}");
            return ExitCode::SUCCESS;
        }
    };
    let ctx = Context::new();
    let mut answered = false;
    let result = p.send(&ctx, "fix & test", &mut |e| {
        print_event(&e);
        if e.kind == PERMISSION_REQUESTED {
            if let Err(err) = p.answer_permission(e.str("request_id"), !answered) {
                println!("answer: {err}");
            }
            answered = true;
        }
        if cancel_at_start && (e.kind == SESSION_STARTED || e.kind == TEXT_DELTA) {
            ctx.cancel();
        }
    });
    match result {
        Ok(()) => println!("send: <nil>"),
        Err(err) => println!("send: {err}"),
    }
    println!("session: {}", p.session_id());
    match p.cleanup() {
        Ok(()) => println!("cleanup: <nil>"),
        Err(err) => println!("cleanup: {err}"),
    }
    ExitCode::SUCCESS
}

fn display() -> ExitCode {
    let mut input = Vec::new();
    if std::io::stdin().read_to_end(&mut input).is_err() {
        return ExitCode::from(2);
    }
    let Ok(value) = gojson::decode(&input) else {
        return ExitCode::from(2);
    };
    let Value::Array(commands) = &value else {
        return ExitCode::from(2);
    };
    let mut shown = Vec::with_capacity(commands.len());
    for command in commands {
        let Value::String(command) = command else {
            return ExitCode::from(2);
        };
        shown.push(Value::String(display_command(command)));
    }
    let mut out = String::new();
    if gojson::encode_compact(&Value::Array(shown), true, &mut out).is_err() {
        return ExitCode::from(1);
    }
    println!("{out}");
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("map") if args.len() == 6 => map_fixture(&args[1..]),
        Some("display") if args.len() == 1 => display(),
        Some("turn") if args.len() >= 6 => {
            turn(&args[1..6], args.get(6).is_some_and(|a| a == "cancel"))
        }
        _ => ExitCode::from(2),
    }
}
