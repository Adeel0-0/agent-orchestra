//! A test tool that runs the Rust app server. It is the Rust match for
//! `tests/parity/apptool` (Go): the comparison suite (`tests/parity/app_test.go`)
//! sends the same raw HTTP requests to both. As an example, it is never built into a
//! release.
//!
//! ```text
//! app_tool <data-folder> ui|api [picker] [agents]
//! ```
//!
//! It reads the launch token from the first line of stdin (a made-up test token, never
//! a real one, and never a command argument), opens the store in `<data-folder>`, and
//! serves on a random 127.0.0.1 port. "ui" serves the embedded UI and the bootstrap
//! exchange; "api" serves the API only; "picker" adds a folder picker that answers
//! "/picked/folder"; "agents" gives every session [`Scripted`], the made-up agent of
//! Go's apptool. No OpenRouter key is ever reported. `GET /api/players` reports fixed,
//! made-up players and a one-model catalog, as Go's apptool does.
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
//! journal <session-id>                 -> journal <payloads, tab-separated> | error <text>
//! ```
//!
//! "flood" publishes `count` `text.delta` events whose text is `bytes` x's.

use std::collections::BTreeMap;
use std::io::{self, BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use orchestra::app::server::{reserve_listener, start};
use orchestra::app::{App, AppConfig, BOOTSTRAP_TTL, PlayerHealth, Web};
use orchestra::gojson::{self, Value};
use orchestra::players::{
    self, CleanupError, Context, Emit, Event, PermissionError, Player, SendError,
};
use orchestra::store::{Session, Store};

/// How many bootstrap nonces the tool prints.
const NONCES: usize = 4;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut valid = args.len() >= 2 && !args[0].is_empty() && (args[1] == "ui" || args[1] == "api");
    let (mut picker, mut agents) = (false, false);
    for extra in args.iter().skip(2) {
        match extra.as_str() {
            "picker" if !picker && !agents => picker = true,
            "agents" if !agents => agents = true,
            _ => valid = false,
        }
    }
    if !valid {
        eprintln!("usage: app_tool <data-folder> ui|api [picker] [agents]");
        return ExitCode::from(2);
    }
    match run(Path::new(&args[0]), args[1] == "ui", picker, agents) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(1)
        }
    }
}

fn run(
    data: &Path,
    ui: bool,
    picker: bool,
    agents: bool,
) -> Result<(), Box<dyn std::error::Error>> {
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
        player_health: Some(Arc::new(fixed_players)),
        models: Some(Arc::new(|| {
            let model = BTreeMap::from([
                ("id".to_owned(), Value::String("vendor/model<1>".to_owned())),
                ("name".to_owned(), Value::String("Model & co".to_owned())),
                ("context_length".to_owned(), Value::Number(128_000.0)),
            ]);
            Ok(Some(vec![Value::Object(model)]))
        })),
        key_present: Some(Arc::new(|| false)),
        folder_picker: if picker {
            Some(Arc::new(|| Ok("/picked/folder".to_owned())))
        } else {
            None
        },
        web: ui.then(Web::embedded),
        log: None,
        factory: if agents {
            let turns = Turns::default();
            Some(Arc::new(move |s: &Session, cwd: &str| {
                Ok(Box::new(Scripted::new(s, cwd, &turns)) as Box<dyn Player>)
            }))
        } else {
            None
        },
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

/// The made-up player health `GET /api/players` reports (Go's `fixedPlayers` in
/// `tests/parity/apptool`).
fn fixed_players() -> Vec<PlayerHealth> {
    let text = |s: &str| Some(s.to_owned());
    vec![
        PlayerHealth {
            id: "codex".to_owned(),
            name: "Codex".to_owned(),
            path: text("C:/bin/codex"),
            version: text("codex 1.0"),
            ..PlayerHealth::default()
        },
        PlayerHealth {
            id: "claude".to_owned(),
            name: "Claude".to_owned(),
            fix: text("Install <claude> & log in"),
            ..PlayerHealth::default()
        },
        PlayerHealth {
            id: "openrouter".to_owned(),
            name: "OpenRouter".to_owned(),
            logged_in: Some(false),
            ..PlayerHealth::default()
        },
    ]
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
        "journal" => match app.journal(rest, 0, 1000) {
            Ok(records) => {
                let payloads: Vec<String> = records.into_iter().map(|r| r.payload).collect();
                format!("journal {}", payloads.join("\t"))
            }
            Err(err) => format!("error {err}"),
        },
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

/// Counts each session's scripted turns: every turn gets a new player.
type Turns = Arc<Mutex<BTreeMap<String, usize>>>;

/// The made-up agent of "agents" mode (Go's `scriptedPlayer` in `tests/parity/apptool`).
/// It reads the prompt's first word: `echo <text>`, `ask`, `wait`, `fail` or `silent`;
/// anything else just completes. It starts no processes. In a run the session's model
/// is the script instead; its steps are listed at Go's `scriptedPlayer`.
struct Scripted {
    pending: Mutex<Option<Pending>>,
    /// The turns of the session's script.
    script: Option<Vec<String>>,
    cwd: PathBuf,
    session: String,
    turns: Turns,
    stuck: AtomicBool,
}

/// The waiting "ask": its answer, and a context woken when the answer arrives.
struct Pending {
    answer: Arc<Mutex<Option<bool>>>,
    wake: Context,
}

fn event<const N: usize>(kind: &str, pairs: [(&str, Value); N]) -> Event {
    Event::new(
        kind,
        pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
    )
}

fn text(s: &str) -> Value {
    Value::String(s.to_owned())
}

fn cut(s: &str) -> (&str, &str) {
    s.split_once(' ').unwrap_or((s, ""))
}

impl Scripted {
    fn new(session: &Session, cwd: &str, turns: &Turns) -> Self {
        let script = session
            .model
            .as_deref()
            .and_then(|m| m.strip_prefix("script "));
        Self {
            pending: Mutex::default(),
            script: script.map(|s| s.split('|').map(str::to_owned).collect()),
            cwd: PathBuf::from(cwd),
            session: session.id.clone(),
            turns: Arc::clone(turns),
            stuck: AtomicBool::new(false),
        }
    }

    /// Asks for a permission and waits for the answer or a cancel.
    fn ask(&self, ctx: &Context, emit: Emit<'_>) -> Result<(), SendError> {
        let answer = Arc::new(Mutex::new(None));
        let wake = ctx.child();
        *self.pending.lock().unwrap_or_else(PoisonError::into_inner) = Some(Pending {
            answer: Arc::clone(&answer),
            wake: wake.clone(),
        });
        let input = BTreeMap::from([("path".to_owned(), text("a.txt"))]);
        emit(event(
            players::PERMISSION_REQUESTED,
            [
                ("request_id", text("req-1")),
                ("tool", text("write_file")),
                ("input", Value::Object(input)),
                ("reason", text("scripted")),
            ],
        ));
        wake.wait();
        let answered = *answer.lock().unwrap_or_else(PoisonError::into_inner);
        let allow = answered.ok_or(SendError::Cancelled)?;
        emit(event(
            players::TEXT_DELTA,
            [("text", text(if allow { "allowed" } else { "denied" }))],
        ));
        Ok(())
    }

    /// Runs the script's next turn.
    fn follow(&self, script: &[String], ctx: &Context, emit: Emit<'_>) -> Result<(), SendError> {
        let turn = {
            let mut turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
            let next = turns.entry(self.session.clone()).or_insert(0);
            *next += 1;
            *next - 1
        };
        for step in script[turn.min(script.len() - 1)].split(';') {
            let (word, rest) = cut(step);
            let (first, second) = cut(rest);
            let count: usize = first.parse().unwrap_or(0);
            let mut say = |s: &str| {
                let said = text(&s.replace('~', "\n"));
                emit(event(players::TEXT_DELTA, [("text", said)]));
            };
            match word {
                "say" => say(rest),
                "flood" => (0..count).for_each(|_| say(second)),
                "write" => self.write(first, &format!("{second}\n"))?,
                "files" => {
                    for i in 0..count {
                        self.write(&format!("many/file-{i:04}.txt"), "")?;
                    }
                }
                "big" => {
                    let lines: String = (0..count).map(|i| format!("line {i}\n")).collect();
                    self.write("greeting.txt", &lines)?;
                }
                "ask" => self.ask(ctx, &mut *emit)?,
                "quota" | "error" => {
                    let kind = if word == "quota" { "quota" } else { "other" };
                    emit(event(
                        players::ERROR,
                        [
                            ("message", text(&format!("scripted {word}"))),
                            ("kind", text(kind)),
                            ("retryable", Value::Bool(false)),
                        ],
                    ));
                    let stop = [("stop_reason", text("error"))];
                    emit(event(players::TURN_COMPLETED, stop));
                    return Ok(());
                }
                "fail" => return Err(SendError::Failed("scripted failure".to_owned())),
                "wait" => {
                    ctx.wait();
                    return Err(SendError::Cancelled);
                }
                "stuck" => self.stuck.store(true, Ordering::SeqCst),
                _ => {}
            }
        }
        let stop = [("stop_reason", text("end_turn"))];
        emit(event(players::TURN_COMPLETED, stop));
        Ok(())
    }

    fn write(&self, name: &str, text: &str) -> Result<(), SendError> {
        let path = self.cwd.join(name);
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, text))
            .map_err(|err| SendError::Failed(err.to_string()))
    }
}

impl Player for Scripted {
    fn id(&self) -> &str {
        "scripted"
    }

    fn session_id(&self) -> String {
        String::new()
    }

    fn send(&self, ctx: &Context, prompt: &str, emit: Emit<'_>) -> Result<(), SendError> {
        if let Some(script) = &self.script {
            return self.follow(script, ctx, emit);
        }
        let (word, rest) = prompt.split_once(' ').unwrap_or((prompt, ""));
        match word {
            "echo" => emit(event(players::TEXT_DELTA, [("text", text(rest))])),
            "ask" => self.ask(ctx, emit)?,
            "wait" => {
                ctx.wait();
                return Err(SendError::Cancelled);
            }
            "fail" => return Err(SendError::Failed("scripted failure".to_owned())),
            "silent" => return Ok(()),
            _ => {}
        }
        emit(event(
            players::TURN_COMPLETED,
            [("stop_reason", text("end_turn"))],
        ));
        Ok(())
    }

    fn answer_permission(&self, request_id: &str, allow: bool) -> Result<(), PermissionError> {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if request_id != "req-1" {
            return Err(PermissionError::Write(
                "permission request is not pending".to_owned(),
            ));
        }
        let Some(waiting) = pending.take() else {
            return Err(PermissionError::Write(
                "permission request is not pending".to_owned(),
            ));
        };
        *waiting
            .answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(allow);
        waiting.wake.cancel();
        Ok(())
    }

    fn cleanup(&self) -> Result<(), CleanupError> {
        if self.stuck.load(Ordering::SeqCst) {
            return Err(CleanupError::Start(
                "scripted process still running".to_owned(),
            ));
        }
        Ok(())
    }
}
