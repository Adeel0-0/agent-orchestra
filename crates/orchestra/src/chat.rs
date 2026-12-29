//! `orchestra chat`: talk to any player from the terminal (Go: `internal/chat`).
//!
//! One prompt runs one turn and exits. With no prompt it opens a conversation that keeps
//! the same backend session until you type /exit. Ctrl+C during a turn stops that turn
//! (and kills the CLI's process tree); Ctrl+C at the prompt exits. A closed terminal, `kill`,
//! Ctrl+\ and an output that nobody reads any more stop the turn too, and then end the program.

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::core::config::{PathError, go_abs};
use crate::interrupt;
use crate::players::registry::{self, Spec};
use crate::players::{
    self, Context, ERROR, Event, NewPlayerError, PERMISSION_REQUESTED, Player, SEND_STOP_TIMEOUT,
    SendError, error_event,
};

mod inbox;
mod render;

pub(crate) use inbox::Inbox;
use inbox::Typed;
use render::{Renderer, event_json};

const EXIT_OK: i32 = 0;
const EXIT_TURN_FAILED: i32 = 1;
const EXIT_NOT_READY: i32 = 2;
const EXIT_INTERRUPTED: i32 = 130;

/// `orchestra chat`'s arguments and terminal (Go: `Options`).
pub(crate) struct Options {
    /// The player's id.
    pub(crate) agent: String,
    /// `None` opens a conversation; `-` reads the prompt from stdin.
    pub(crate) prompt: Option<String>,
    /// Empty means the current folder.
    pub(crate) cwd: String,
    /// Empty means the player's default.
    pub(crate) model: String,
    /// Empty means `edit`.
    pub(crate) permission: String,
    /// The backend session to continue; empty starts a new one.
    pub(crate) resume: String,
    /// One JSON event per line; approvals are denied.
    pub(crate) json: bool,
    /// Whether to print colors.
    pub(crate) color: bool,
    /// Whether stdin is a terminal that can answer approval prompts. If not, they are denied.
    pub(crate) interactive: bool,
    /// Finds the player.
    pub(crate) lookup: fn(&str) -> Result<Spec, NewPlayerError>,
    /// How long a stopped turn may take to end.
    pub(crate) stop_timeout: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            agent: String::new(),
            prompt: None,
            cwd: String::new(),
            model: String::new(),
            permission: String::new(),
            resume: String::new(),
            json: false,
            color: false,
            interactive: false,
            lookup: registry::get,
            stop_timeout: SEND_STOP_TIMEOUT,
        }
    }
}

/// Where a chat writes. The threads of a turn write too.
pub(crate) type Output = Box<dyn Write + Send>;

/// Runs `orchestra chat` and returns the exit code (Go: `Run`). `catch` starts to report
/// signals to the inbox; it is called once everything was checked, so that they end the program
/// until then.
pub(crate) fn run(
    opts: Options,
    mut stdin: Box<dyn Read + Send>,
    out: Output,
    mut err_out: Output,
    catch: impl FnOnce(Inbox) -> io::Result<()>,
) -> i32 {
    let (cwd, prompt) = match folder_and_prompt(&opts, &mut *stdin) {
        Ok(found) => found,
        Err(problem) => {
            let _ = writeln!(err_out, "[FAILED] {problem}");
            return EXIT_NOT_READY;
        }
    };
    let permission = match opts.permission.as_str() {
        "" => "edit",
        given => given,
    };
    // Validate model, resume and project before health checks, with actionable errors.
    let made = (opts.lookup)(&opts.agent).and_then(|spec| {
        let player = (spec.new)(players::Options {
            cwd: cwd.clone(),
            model: opts.model.clone(),
            permission: permission.to_owned(),
            session_id: opts.resume.clone(),
            ..players::Options::default()
        })?;
        Ok((spec, player))
    });
    let (spec, player) = match made {
        Ok(made) => made,
        Err(err) => {
            let _ = writeln!(err_out, "[FAILED] {err}");
            return EXIT_NOT_READY;
        }
    };
    let health = registry::check(&spec);
    if !health.ready() {
        let problem = if health.path.is_empty() {
            "not installed"
        } else {
            "not logged in"
        };
        let _ = write!(
            err_out,
            "{} is not ready: {problem}.\n  fix: {}\n",
            spec.display_name, health.fix
        );
        return EXIT_NOT_READY;
    }

    let inbox = Inbox::new(stdin);
    if let Err(err) = catch(inbox.clone()) {
        let _ = writeln!(
            err_out,
            "orchestra: warning: Ctrl+C will end the program at once: {err}"
        );
    }
    let renderer = (!opts.json).then(|| Renderer::new(opts.color, &spec.login_hint, &cwd));
    let mut session = Session {
        player: Arc::from(player),
        screen: Arc::new(Mutex::new(Screen {
            out,
            renderer,
            inbox: inbox.clone(),
        })),
        err_out: Some(err_out),
        inbox,
        ask: opts.interactive && !opts.json,
        stop_timeout: opts.stop_timeout,
        unsafe_: false,
    };
    match prompt {
        Some(prompt) => session.one_turn(&prompt, opts.json),
        None => {
            let greeting = format!(
                "{} in {cwd}  [{permission}]  /exit to quit\n",
                spec.display_name
            );
            session.conversation(greeting)
        }
    }
}

/// The project folder as a full path, and the prompt.
fn folder_and_prompt(
    opts: &Options,
    stdin: &mut dyn Read,
) -> Result<(String, Option<String>), String> {
    let cwd = match opts.cwd.as_str() {
        "" => ".",
        given => given,
    };
    let cwd = go_abs(cwd).unwrap_or_else(|_| cwd.to_owned());
    if !std::fs::metadata(&cwd).is_ok_and(|found| found.is_dir()) {
        return Err(format!("Not a folder: {cwd}"));
    }
    if opts.prompt.as_deref() != Some("-") {
        return Ok((cwd, opts.prompt.clone()));
    }
    let mut data = Vec::new();
    stdin
        .read_to_end(&mut data)
        .map_err(|err| PathError::new("read", "/dev/stdin", err).to_string())?;
    let prompt = orchestra_platform::keys::text_from_bytes(&data);
    Ok((cwd, Some(prompt)))
}

/// Stdout and how events look on it. Writing can wait for ever when nobody reads it.
struct Screen {
    out: Output,
    /// `None` in JSON mode.
    renderer: Option<Renderer>,
    inbox: Inbox,
}

impl Screen {
    /// Writes at once, also half a line. When nobody reads the output any more (`chat | head`),
    /// that ends the program like a signal on Linux and macOS: the agent must not go on unseen.
    /// Other errors are ignored as in Go.
    fn write(&mut self, text: &str) {
        let written = self
            .out
            .write_all(text.as_bytes())
            .and_then(|()| self.out.flush());
        if cfg!(unix) && written.is_err_and(|err| err.kind() == io::ErrorKind::BrokenPipe) {
            self.inbox.signal(Some(interrupt::CLOSED_OUTPUT));
        }
    }

    fn display(&mut self, evt: &Event) {
        let text = match &mut self.renderer {
            Some(renderer) => renderer.show(evt),
            None => event_json(evt) + "\n",
        };
        self.write(&text);
    }
}

struct Session {
    player: Arc<dyn Player>,
    screen: Arc<Mutex<Screen>>,
    /// `None` once the warning about a stuck agent took it.
    err_out: Option<Output>,
    inbox: Inbox,
    /// Whether approvals are asked for; otherwise they are denied.
    ask: bool,
    stop_timeout: Duration,
    /// Something the agent started may still be running.
    unsafe_: bool,
}

/// How a turn ended.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ended {
    Ok,
    /// An error event was seen, or cleaning up failed.
    Failed,
    /// Ctrl+C or a signal that ends the program.
    Stopped,
}

impl Session {
    /// Writes while no turn runs; false if that is blocked and a signal came.
    fn say(&self, text: String) -> bool {
        let screen = Arc::clone(&self.screen);
        self.inbox
            .written(false, move || lock(&screen).write(&text))
    }

    /// Ends the conversation because of a signal.
    fn end_at_prompt(&self) -> i32 {
        let screen = Arc::clone(&self.screen);
        self.inbox.written(true, move || lock(&screen).write("\n"));
        self.inbox.ended_by().map_or(EXIT_OK, interrupt::exit_code)
    }

    fn one_turn(&mut self, prompt: &str, json: bool) -> i32 {
        let ended = self.turn(prompt);
        // After a failed cleanup, a stuck turn may still be changing the player.
        if self.unsafe_ {
            return EXIT_TURN_FAILED;
        }
        let id = self.player.session_id();
        if !id.is_empty()
            && !json
            && let Some(mut err_out) = self.err_out.take()
        {
            self.inbox.written(false, move || {
                let _ = writeln!(err_out, "session: {id}  (continue with --resume {id})");
            });
        }
        if let Some(signal) = self.inbox.ended_by() {
            return interrupt::exit_code(signal);
        }
        match ended {
            Ended::Ok => EXIT_OK,
            Ended::Failed => EXIT_TURN_FAILED,
            Ended::Stopped => EXIT_INTERRUPTED,
        }
    }

    /// The interactive conversation (Go: `loop`).
    fn conversation(&mut self, greeting: String) -> i32 {
        if !self.say(greeting) {
            return self.end_at_prompt();
        }
        loop {
            if !self.say("\n> ".to_owned()) {
                return self.end_at_prompt();
            }
            let line = match self.inbox.typed() {
                Typed::Line(line) => line,
                Typed::End => {
                    self.say("\n".to_owned());
                    return EXIT_OK;
                }
                Typed::Interrupted => return self.end_at_prompt(),
            };
            match line.trim() {
                "" => {}
                "/exit" | "/quit" => return EXIT_OK,
                "/session" => {
                    let id = match self.player.session_id() {
                        id if id.is_empty() => "(none yet)".to_owned(),
                        id => id,
                    };
                    if !self.say(id + "\n") {
                        return self.end_at_prompt();
                    }
                }
                prompt => {
                    self.turn(prompt);
                    if self.unsafe_ {
                        // Another turn could clash with what is still running.
                        return EXIT_TURN_FAILED;
                    }
                    if let Some(signal) = self.inbox.ended_by() {
                        return interrupt::exit_code(signal);
                    }
                }
            }
        }
    }

    /// Runs one turn. Ctrl+C and the signals that end the program cancel it and kill the backend. If it can't be confirmed that
    /// everything stopped, `unsafe_` is set.
    fn turn(&mut self, prompt: &str) -> Ended {
        let ctx = Context::new();
        let turn = Arc::new(Turn {
            player: Arc::clone(&self.player),
            screen: Arc::clone(&self.screen),
            inbox: self.inbox.clone(),
            ctx: ctx.clone(),
            ask: self.ask,
            failed: AtomicBool::new(false),
            ended: AtomicBool::new(false),
        });
        let (sending, prompt) = (Arc::clone(&turn), prompt.to_owned());
        let started = std::thread::Builder::new().spawn(move || {
            let mut result = Report(&sending.inbox, Err(SendError::Lost));
            result.1 = sending
                .player
                .send(&sending.ctx, &prompt, &mut |evt| sending.emit(&evt));
        });
        if let Err(err) = started {
            // Nothing runs, so there is nothing to clean up.
            self.display(&error_event(&format!(
                "could not start a turn thread: {err}"
            )));
            return Ended::Failed;
        }
        if let Some(result) = self.inbox.turn_ended(&ctx) {
            let mut ok = !turn.failed.load(Ordering::SeqCst);
            if let Err(err) = result
                && err != SendError::Cancelled
            {
                ok = false;
                self.display(&error_event(&err.to_string()));
            }
            return if self.cleaned_up() && ok {
                Ended::Ok
            } else {
                Ended::Failed
            };
        }

        let stopped = self.inbox.turn_ended_within(self.stop_timeout).is_some();
        turn.ended.store(true, Ordering::SeqCst);
        if stopped {
            if self.cleaned_up() {
                let mut screen = lock(&self.screen);
                if let Some(text) = screen.renderer.as_mut().map(Renderer::stopped) {
                    screen.write(&text);
                }
            }
        } else {
            // It may be stuck writing to stdout, so don't write or lock anything there.
            self.unsafe_ = true;
            self.warn_stuck();
        }
        Ended::Stopped
    }

    fn display(&self, evt: &Event) {
        lock(&self.screen).display(evt);
    }

    /// Whether the turn's processes stopped, with a warning if that isn't confirmed (Go:
    /// `checkCleanup`).
    fn cleaned_up(&mut self) -> bool {
        let Err(err) = self.player.cleanup() else {
            return true;
        };
        self.unsafe_ = true;
        self.display(&error_event(&cleanup_warning(&err.to_string())));
        false
    }

    /// Warns on stderr, without waiting long in case that is blocked too.
    fn warn_stuck(&mut self) {
        let Some(mut err_out) = self.err_out.take() else {
            return;
        };
        let (written, done) = channel::<()>();
        let _ = std::thread::Builder::new().spawn(move || {
            let warning = cleanup_warning(&SendError::Stuck.to_string());
            let _ = writeln!(err_out, "[FAILED] {warning}");
            drop(written);
        });
        let _ = done.recv_timeout(inbox::BLOCKED_LIMIT);
    }
}

fn cleanup_warning(reason: &str) -> String {
    format!(
        "Agent cleanup failed ({reason}). Stop any leftover processes before you work in this folder again."
    )
}

fn lock(screen: &Mutex<Screen>) -> std::sync::MutexGuard<'_, Screen> {
    screen.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Tells the inbox how a send ended, also when it panicked.
struct Report<'a>(&'a Inbox, inbox::Sent);

impl Drop for Report<'_> {
    fn drop(&mut self) {
        self.0.sent(std::mem::replace(&mut self.1, Ok(())));
    }
}

/// One turn, as its sending thread sees it.
struct Turn {
    player: Arc<dyn Player>,
    screen: Arc<Mutex<Screen>>,
    inbox: Inbox,
    ctx: Context,
    ask: bool,
    /// An error event was seen.
    failed: AtomicBool,
    /// A stuck turn must not write to the terminal later.
    ended: AtomicBool,
}

impl Turn {
    /// Runs `write` with the screen, unless the turn has ended.
    fn on_screen(&self, write: impl FnOnce(&mut Screen)) -> bool {
        if self.ended.load(Ordering::SeqCst) {
            return false;
        }
        let mut screen = lock(&self.screen);
        if self.ended.load(Ordering::SeqCst) {
            return false;
        }
        write(&mut screen);
        true
    }

    fn show(&self, evt: &Event) -> bool {
        self.on_screen(|screen| {
            if evt.kind == ERROR {
                self.failed.store(true, Ordering::SeqCst);
            }
            screen.display(evt);
        })
    }

    fn emit(&self, evt: &Event) {
        if !self.show(evt) || evt.kind != PERMISSION_REQUESTED {
            return;
        }
        let allow = self.ask_permission();
        if let Err(err) = self.player.answer_permission(evt.str("request_id"), allow) {
            self.show(&error_event(&err.to_string()));
        }
    }

    /// Asks on the terminal. Only an explicit yes grants an action. A cancelled turn denies,
    /// also if an answer came at the same time.
    fn ask_permission(&self) -> bool {
        if !self.ask
            || self.ctx.is_cancelled()
            || !self.on_screen(|screen| screen.write("Allow this action? [y/N] "))
        {
            return false;
        }
        let Some(answer) = self.inbox.answer(&self.ctx) else {
            return false;
        };
        let answer = answer.trim();
        !self.ctx.is_cancelled()
            && (answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes"))
    }
}

#[cfg(test)]
#[path = "chat/chat_tests.rs"]
mod tests;
