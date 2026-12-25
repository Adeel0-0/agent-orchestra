//! Go: the chat runs of `internal/chat/chat_test.go`.

use std::cell::RefCell;
use std::io::Cursor;
use std::sync::Condvar;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Instant;

use super::*;
use crate::gojson::{self, Value};
use crate::players::registry::Health;
use crate::players::tests::TempDir;
use crate::players::{
    CleanupError, Emit, PermissionError, SESSION_STARTED, TEXT_DELTA, TURN_COMPLETED,
};

/// Far more than a turn needs.
const LONG: Duration = Duration::from_secs(20);
const SHORT: Duration = Duration::from_millis(50);

type Script = Box<dyn Fn(&Fake, &Context, Emit<'_>) -> inbox::Sent + Send + Sync>;

/// Go: `fakePlayer`.
struct Fake {
    session: Mutex<String>,
    turns: Mutex<Vec<String>>,
    answers: Mutex<Vec<bool>>,
    cleanup: Result<(), CleanupError>,
    script: Script,
}

impl Player for Arc<Fake> {
    fn id(&self) -> &'static str {
        "fake"
    }
    fn session_id(&self) -> String {
        self.session.lock().unwrap().clone()
    }
    fn send(&self, ctx: &Context, prompt: &str, emit: Emit<'_>) -> inbox::Sent {
        self.turns.lock().unwrap().push(prompt.to_owned());
        (self.script)(self, ctx, emit)
    }
    fn answer_permission(&self, _: &str, allow: bool) -> Result<(), PermissionError> {
        self.answers.lock().unwrap().push(allow);
        Ok(())
    }
    fn cleanup(&self) -> Result<(), CleanupError> {
        self.cleanup.clone()
    }
}

fn event(kind: &str, data: &str) -> Event {
    let data = gojson::decode(data.as_bytes()).ok();
    Event::new(kind, data.and_then(Value::into_object).unwrap())
}

fn reply(player: &Fake, text: &str, emit: Emit<'_>) -> inbox::Sent {
    "sess-1".clone_into(&mut player.session.lock().unwrap());
    emit(event(
        SESSION_STARTED,
        r#"{"backend_session_id": "sess-1", "model": null}"#,
    ));
    emit(Event::new(
        TEXT_DELTA,
        players::data([("text", players::text(text))]),
    ));
    emit(event(TURN_COMPLETED, r#"{"stop_reason": "end_turn"}"#));
    Ok(())
}

fn fake(
    script: impl Fn(&Fake, &Context, Emit<'_>) -> inbox::Sent + Send + Sync + 'static,
) -> Arc<Fake> {
    failing(Ok(()), script)
}

fn failing(
    cleanup: Result<(), CleanupError>,
    script: impl Fn(&Fake, &Context, Emit<'_>) -> inbox::Sent + Send + Sync + 'static,
) -> Arc<Fake> {
    Arc::new(Fake {
        session: Mutex::default(),
        turns: Mutex::default(),
        answers: Mutex::default(),
        cleanup,
        script: Box::new(script),
    })
}

/// Go: `replyScript`.
fn replying(text: &'static str) -> Arc<Fake> {
    fake(move |player, _, emit| reply(player, text, emit))
}

thread_local! {
    /// The player that `lookup`'s spec makes on this thread.
    static PLAYER: RefCell<Option<Arc<Fake>>> = const { RefCell::new(None) };
}

fn lookup(id: &str) -> Result<Spec, NewPlayerError> {
    if id != "fake" {
        let known = format!("Unknown player '{id}'. Known: fake");
        return Err(NewPlayerError::Unknown(known));
    }
    Ok(Spec {
        id: "fake".into(),
        display_name: "Fake Player".into(),
        executable: String::new(),
        install_hint: String::new(),
        login_hint: "fake login".into(),
        login_check: None,
        new: |_| Ok(Box::new(PLAYER.take().unwrap())),
        health: Some(|| Health {
            path: "/bin/fake".into(),
            logged_in: Some(true),
            ..Health::default()
        }),
    })
}

/// What was written; clones share it. Text with `BLOCK` waits until `release`.
#[derive(Clone, Default)]
struct Written(Arc<Shared>);

#[derive(Default)]
struct Shared {
    data: Mutex<Vec<u8>>,
    /// Whether `BLOCK` may go on.
    released: Mutex<bool>,
    changed: Condvar,
}

impl Written {
    fn text(&self) -> String {
        String::from_utf8(self.0.data.lock().unwrap().clone()).unwrap()
    }
    fn release(&self) {
        *self.0.released.lock().unwrap() = true;
        self.0.changed.notify_all();
    }
}

impl Write for Written {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.data.lock().unwrap().extend_from_slice(data);
        if data.starts_with(b"BLOCK") {
            let released = self.0.released.lock().unwrap();
            drop(self.0.changed.wait_while(released, |ok| !*ok).unwrap());
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Lines from a channel, like a terminal someone types on.
struct Typing(Receiver<&'static str>);

impl Read for Typing {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let line = self.0.recv().unwrap_or_default();
        buf[..line.len()].copy_from_slice(line.as_bytes());
        Ok(line.len())
    }
}

/// Go: `harness`.
struct Harness {
    opts: Options,
    player: Arc<Fake>,
    stdin: Box<dyn Read + Send>,
    out: Written,
    err: Written,
    _dir: TempDir,
}

impl Harness {
    fn new(player: &Arc<Fake>, prompt: Option<&str>) -> Self {
        let dir = TempDir::new("chat");
        Self {
            opts: Options {
                agent: "fake".into(),
                prompt: prompt.map(str::to_owned),
                cwd: dir.path(),
                lookup,
                ..Options::default()
            },
            player: Arc::clone(player),
            stdin: Box::new(io::empty()),
            out: Written::default(),
            err: Written::default(),
            _dir: dir,
        }
    }

    fn typed(mut self, text: &'static str) -> Self {
        self.stdin = Box::new(Cursor::new(text));
        self
    }

    /// Runs the chat here; `catch` gets the inbox for Ctrl+C.
    fn run_with(self, catch: impl FnOnce(Inbox)) -> (i32, String, String) {
        PLAYER.set(Some(self.player));
        let (out, err) = (self.out.clone(), self.err.clone());
        let code = run(self.opts, self.stdin, Box::new(out), Box::new(err), |i| {
            catch(i);
            Ok(())
        });
        (code, self.out.text(), self.err.text())
    }

    fn run(self) -> (i32, String, String) {
        self.run_with(drop)
    }

    /// Runs the chat on another thread and returns its inbox and where its result comes.
    fn start(self) -> (Inbox, Receiver<(i32, String, String)>) {
        let ((ready, inbox), (done, result)) = (channel(), channel());
        std::thread::spawn(move || {
            let ran = self.run_with(|inbox| ready.send(inbox).unwrap());
            let _ = done.send(ran);
        });
        (inbox.recv_timeout(LONG).unwrap(), result)
    }
}

/// Go: `TestOneShotChat`.
#[test]
fn one_shot_chat() {
    let player = replying("hello there\n");
    let (code, out, err) = Harness::new(&player, Some("hi")).run();
    assert_eq!((code, out.as_str()), (0, "hello there\n\n"), "{err}");
    assert_eq!(err, "session: sess-1  (continue with --resume sess-1)\n");
    assert_eq!(*player.turns.lock().unwrap(), ["hi"]);
}

/// Go: `TestOneShotPromptFromStdin`.
#[test]
fn one_shot_prompt_from_stdin() {
    let player = replying("ok");
    let ran = Harness::new(&player, Some("-"))
        .typed("from stdin & more\n")
        .run();
    assert_eq!(ran.0, 0);
    assert_eq!(*player.turns.lock().unwrap(), ["from stdin & more\n"]);
}

/// Go: `TestOneShotErrorExitsOne`.
#[test]
fn one_shot_error_exits_one() {
    let player = fake(|_, _, emit| {
        emit(event(
            ERROR,
            r#"{"message": "expired", "kind": "auth", "retryable": false}"#,
        ));
        emit(event(TURN_COMPLETED, r#"{"stop_reason": "error"}"#));
        Ok(())
    });
    let (code, out, err) = Harness::new(&player, Some("hi")).run();
    assert_eq!(
        (code, out.as_str()),
        (1, "error: expired\n  fix: fake login\n[error]\n")
    );
    assert_eq!(err, "", "no session, no hint");
}

/// A send that fails, or panics, fails the turn and says why (Go: `turn`; a panic ends the
/// Go program).
#[test]
fn a_failed_or_lost_send_fails_the_turn() {
    let failed = fake(|_, _, _| Err(SendError::Failed("no pipe".into())));
    let (code, out, _) = Harness::new(&failed, Some("hi")).run();
    assert_eq!((code, out.as_str()), (1, "error: no pipe\n"));
    let panics = fake(|_, _, _| panic!("a test's panic"));
    let (code, out, _) = Harness::new(&panics, Some("hi")).run();
    assert_eq!(
        (code, out.as_str()),
        (1, "error: the agent's turn ended without a result\n")
    );
}

/// Go: `TestJSONModePrintsEventsAndDeniesApprovals`.
#[test]
fn json_mode_prints_events_and_denies_approvals() {
    let player = fake(|player, _, emit| {
        emit(event(
            PERMISSION_REQUESTED,
            r#"{"request_id": "r1", "tool": "write_file", "input": {"path": "é.txt"}, "reason": ""}"#,
        ));
        reply(player, "done", emit)
    });
    let mut h = Harness::new(&player, Some("hi")).typed("y\n");
    (h.opts.json, h.opts.interactive) = (true, true);
    let (code, out, err) = h.run();
    assert_eq!((code, err.as_str()), (0, ""), "no session hint");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 4, "{out}");
    assert_eq!(
        lines[0],
        r#"{"type": "permission.requested", "input": {"path": "é.txt"}, "reason": "", "request_id": "r1", "tool": "write_file"}"#
    );
    for line in lines {
        let obj = gojson::decode(line.as_bytes()).ok().unwrap();
        assert!(obj.into_object().unwrap().contains_key("type"), "{line}");
    }
    assert_eq!(*player.answers.lock().unwrap(), [false]);
}

fn asking() -> Arc<Fake> {
    fake(|_, _, emit| {
        emit(event(
            PERMISSION_REQUESTED,
            r#"{"request_id": "r1", "tool": "shell", "input": {"command": "ls"}}"#,
        ));
        Ok(())
    })
}

/// Go: `TestInteractiveApproval` (extra: other answers).
#[test]
fn interactive_approval() {
    for (typed, allowed) in [
        ("Yes\n", true),
        (" y \r\n", true),
        ("Y", true),
        ("yes please\n", false),
        ("n\n", false),
        ("\n", false),
        ("", false),
    ] {
        let player = asking();
        let mut h = Harness::new(&player, Some("hi")).typed(typed);
        h.opts.interactive = true;
        let (_, out, _) = h.run();
        assert_eq!(*player.answers.lock().unwrap(), [allowed], "{typed:?}");
        assert_eq!(
            out, "  ? shell: {\"command\": \"ls\"}\nAllow this action? [y/N] ",
            "{typed:?}"
        );
    }
}

/// Go: `TestNonInteractiveApprovalDenies`.
#[test]
fn non_interactive_approval_denies() {
    let player = asking();
    let (_, out, _) = Harness::new(&player, Some("hi")).typed("y\n").run();
    assert_eq!(*player.answers.lock().unwrap(), [false]);
    assert!(!out.contains("Allow"), "{out}");
}

/// Go: `TestInteractiveConversation`.
#[test]
fn interactive_conversation() {
    let player = replying("pong\n");
    let mut h = Harness::new(&player, None).typed("/session\n\nping\n/session\n/exit\nnever\n");
    h.opts.permission = "read-only".into();
    let want = format!(
        "Fake Player in {}  [read-only]  /exit to quit\n\
         \n> (none yet)\n\
         \n> \
         \n> pong\n\n\
         \n> sess-1\n\
         \n> ",
        h.opts.cwd
    );
    let (code, out, _) = h.run();
    assert_eq!((code, out), (0, want));
    assert_eq!(*player.turns.lock().unwrap(), ["ping"]);
}

/// Go: `TestInteractiveEOFExits`.
#[test]
fn interactive_eof_exits() {
    let (code, out, _) = Harness::new(&replying("x"), None).run();
    assert!(code == 0 && out.ends_with("\n> \n"), "exit {code} {out:?}");
}

/// Says that it runs, then waits for Ctrl+C.
fn waiting(started: Sender<()>) -> Arc<Fake> {
    let started = Mutex::new(started);
    fake(move |player, ctx, emit| {
        "s9".clone_into(&mut player.session.lock().unwrap());
        emit(event(TEXT_DELTA, r#"{"text": "working"}"#));
        started.lock().unwrap().send(()).unwrap();
        ctx.wait();
        Err(SendError::Cancelled)
    })
}

/// Go: `TestCtrlCStopsTheTurnThenExitsAtThePrompt`.
#[test]
fn ctrl_c_stops_the_turn_then_exits_at_the_prompt() {
    let (started, turn) = channel();
    let (keyboard, typed) = channel();
    let mut h = Harness::new(&waiting(started), None);
    h.stdin = Box::new(Typing(typed));
    let out = h.out.clone();
    let (inbox, result) = h.start();
    keyboard.send("go\n").unwrap();
    turn.recv_timeout(LONG).unwrap();
    inbox.signal(None); // during the turn: stop it
    let limit = Instant::now() + LONG;
    while !out.text().ends_with("[stopped]\n\n> ") {
        assert!(Instant::now() < limit, "not stopped: {:?}", out.text());
        std::thread::sleep(Duration::from_millis(5));
    }
    inbox.signal(None); // at the prompt: exit
    let (code, out, _) = result.recv_timeout(LONG).unwrap();
    assert_eq!(code, 0);
    assert!(out.ends_with("working\n[stopped]\n\n> \n"), "{out:?}");
}

/// Go: `TestOneShotCtrlCExits130`.
#[test]
fn one_shot_ctrl_c_exits_130() {
    let (started, turn) = channel();
    let (inbox, result) = Harness::new(&waiting(started), Some("hi")).start();
    turn.recv_timeout(LONG).unwrap();
    inbox.signal(None);
    let (code, out, err) = result.recv_timeout(LONG).unwrap();
    assert_eq!((code, out.as_str()), (130, "working\n[stopped]\n"));
    assert!(err.contains("--resume s9"), "{err}");
}

/// Go: `TestNotReadyAndUnknownAgent`.
#[test]
fn not_ready_and_unknown_agent() {
    let run = |change: fn(&mut Options)| {
        let player = replying("x");
        let mut h = Harness::new(&player, Some("hi"));
        change(&mut h.opts);
        let (code, out, err) = h.run();
        assert_eq!((code, out.as_str()), (2, ""), "{err}");
        assert_eq!(*player.turns.lock().unwrap(), [""; 0]);
        err
    };
    let err = run(|opts| {
        opts.lookup = |id| {
            let mut spec = lookup(id)?;
            spec.health = Some(|| Health {
                fix: "install fake".into(),
                ..Health::default()
            });
            Ok(spec)
        };
    });
    assert_eq!(
        err,
        "Fake Player is not ready: not installed.\n  fix: install fake\n"
    );
    let err = run(|opts| opts.agent = "nope".into());
    assert_eq!(err, "[FAILED] Unknown player 'nope'. Known: fake\n");
    let err = run(|opts| opts.cwd.push_str("/missing"));
    assert!(err.starts_with("[FAILED] Not a folder: "), "{err}");
}

/// Go: `TestRealRegistryRejectsBadPermission`.
#[test]
fn real_registry_rejects_bad_permission() {
    let mut h = Harness::new(&replying("x"), Some("hi"));
    h.opts.lookup = registry::get;
    (h.opts.agent, h.opts.permission) = ("codex".into(), "yolo".into());
    assert_eq!(h.run().0, 2);
}

fn not_cleaned_up() -> Arc<Fake> {
    let err = CleanupError::Shell("still running".into());
    failing(Err(err), |player, _, emit| reply(player, "hi", emit))
}

/// Go: `TestFailedCleanupEndsTheConversation`.
#[test]
fn failed_cleanup_ends_the_conversation() {
    let player = not_cleaned_up();
    let (code, out, _) = Harness::new(&player, None).typed("first\nsecond\n").run();
    assert_eq!(code, EXIT_TURN_FAILED);
    assert_eq!(*player.turns.lock().unwrap(), ["first"]);
    assert!(
        out.contains("Agent cleanup failed (still running)"),
        "{out}"
    );
}

/// Go: `TestFailedCleanupFailsAOneShotTurn` (extra: no session to resume is named).
#[test]
fn failed_cleanup_fails_a_one_shot_turn() {
    let (code, _, err) = Harness::new(&not_cleaned_up(), Some("go")).run();
    assert_eq!((code, err.as_str()), (EXIT_TURN_FAILED, ""));
}

/// Go: `TestCtrlCReturnsWhenTheAgentNeverStops`.
#[test]
fn ctrl_c_returns_when_the_agent_never_stops() {
    let ((started, turn), (release, released)) = (channel(), channel::<()>());
    let (returned, back) = channel();
    let ends = Mutex::new((started, released, returned));
    let player = fake(move |player, _, emit| {
        let (started, released, returned) = &*ends.lock().unwrap();
        started.send(()).unwrap();
        let _ = released.recv();
        "late".clone_into(&mut player.session.lock().unwrap());
        emit(event(TEXT_DELTA, r#"{"text": "too late"}"#));
        returned.send(()).unwrap();
        Ok(())
    });
    let mut h = Harness::new(&player, Some("go"));
    h.opts.stop_timeout = SHORT;
    let written = h.out.clone();
    let (inbox, result) = h.start();
    turn.recv_timeout(LONG).unwrap();
    inbox.signal(None);
    let (code, _, err) = result.recv_timeout(LONG).unwrap();
    assert_eq!(code, EXIT_TURN_FAILED);
    assert!(err.starts_with("[FAILED] Agent cleanup failed ("), "{err}");
    release.send(()).unwrap();
    back.recv_timeout(LONG).unwrap();
    assert_eq!(written.text(), "", "the stuck turn still wrote");
}

/// Go: `TestCtrlCReturnsWhenTheTerminalIsBlocked`.
#[test]
fn ctrl_c_returns_when_the_terminal_is_blocked() {
    let (returned, back) = channel();
    let returned = Mutex::new(returned);
    let player = fake(move |_, _, emit| {
        emit(event(TEXT_DELTA, r#"{"text": "BLOCK"}"#));
        returned.lock().unwrap().send(()).unwrap();
        Ok(())
    });
    let mut h = Harness::new(&player, Some("go"));
    h.opts.stop_timeout = SHORT;
    let written = h.out.clone();
    let (inbox, result) = h.start();
    let limit = Instant::now() + LONG;
    while written.text().is_empty() {
        assert!(Instant::now() < limit, "nothing was written");
        std::thread::sleep(Duration::from_millis(5));
    }
    inbox.signal(None);
    let (code, _, err) = result.recv_timeout(LONG).unwrap();
    assert_eq!(code, EXIT_TURN_FAILED);
    assert!(err.starts_with("[FAILED] Agent cleanup failed ("), "{err}");
    written.release();
    back.recv_timeout(LONG).unwrap();
}

/// Go: `TestACancelledTurnNeverAcceptsAPermission` (extra: Ctrl+C that nobody answered yet).
#[test]
fn a_cancelled_turn_never_accepts_a_permission() {
    for interrupted in [false, true] {
        let (ctx, inbox) = (Context::new(), Inbox::new(Box::new(Cursor::new("y\n"))));
        inbox.wait_for_a_line();
        if interrupted {
            inbox.signal(None);
            assert_eq!(inbox.answer(&ctx), None);
            assert!(ctx.is_cancelled(), "the agent could go on");
            assert_eq!(inbox.turn_ended(&ctx), None);
        } else {
            ctx.cancel();
        }
        assert_eq!(inbox.answer(&ctx), None);
        assert_eq!(inbox.typed(), Typed::Line("y".into()), "still there");
    }
}

/// Ctrl+D after a part of a line ends the input, though a terminal could give more.
#[test]
fn a_line_without_its_end_is_the_last_one() {
    let (keyboard, typed) = channel();
    for text in ["one\n", "two", "", "never\n"] {
        keyboard.send(text).unwrap();
    }
    let player = replying("ok");
    let mut h = Harness::new(&player, None);
    h.stdin = Box::new(Typing(typed));
    assert_eq!(h.start().1.recv_timeout(LONG).unwrap().0, 0);
    assert_eq!(*player.turns.lock().unwrap(), ["one", "two"]);
}

/// Stdout whose reader is gone after `left` writes, as in `chat | head -1`.
#[cfg(unix)]
struct Closing {
    left: usize,
}

#[cfg(unix)]
impl Write for Closing {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.left -= 1;
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Nothing runs unseen once nobody reads the output (Go: SIGPIPE ends the program).
#[cfg(unix)]
#[test]
fn a_closed_output_ends_the_chat() {
    let ends = |player: &Arc<Fake>, prompt: Option<&str>, left| {
        let h = Harness::new(player, prompt).typed("one\ntwo\n");
        PLAYER.set(Some(h.player));
        let err = Box::new(h.err);
        run(h.opts, h.stdin, Box::new(Closing { left }), err, |_| Ok(()))
    };
    let player = replying("ok");
    assert_eq!(ends(&player, None, 0), 141);
    assert_eq!(*player.turns.lock().unwrap(), [""; 0]);
    let player = fake(|_, ctx, emit| {
        emit(event(TEXT_DELTA, r#"{"text": "a"}"#));
        ctx.wait();
        Err(SendError::Cancelled)
    });
    assert_eq!(ends(&player, Some("go"), 0), 141);
    assert_eq!(ends(&player, None, 2), 141); // the greeting and the first prompt
    assert_eq!(*player.turns.lock().unwrap(), ["go", "one"]);
}

/// Ctrl+C while a question is on the screen denies it and stops the turn (Go: the
/// `ctx.Done()` case of `askPermission`). If the question isn't woken, about one round in
/// three hangs.
#[test]
fn ctrl_c_at_a_question_denies_it() {
    for _ in 0..15 {
        interrupt_a_question();
    }
}

fn interrupt_a_question() {
    let player = fake(|_, ctx, emit| {
        emit(event(PERMISSION_REQUESTED, r#"{"request_id": "r1"}"#));
        ctx.wait();
        Err(SendError::Cancelled)
    });
    let (_keyboard, typed) = channel();
    let mut h = Harness::new(&player, Some("hi"));
    (h.stdin, h.opts.interactive) = (Box::new(Typing(typed)), true);
    let written = h.out.clone();
    let (inbox, result) = h.start();
    let limit = Instant::now() + LONG;
    while !written.text().contains("Allow this action?") {
        assert!(Instant::now() < limit, "no question");
        std::thread::sleep(Duration::from_millis(5));
    }
    inbox.signal(None);
    assert_eq!(result.recv_timeout(LONG).unwrap().0, 130);
    assert_eq!(*player.answers.lock().unwrap(), [false]);
}

/// Go: `TestASignalEndsAConversation` (during a turn; the comparison suite's
/// `TestSignalsStopWhatIsRunning` runs the real program).
#[test]
fn an_ending_signal_ends_the_conversation_after_the_turn() {
    let (started, turn) = channel();
    let (_keyboard, typed) = channel();
    let mut h = Harness::new(&waiting(started), None);
    h.stdin = Box::new(Cursor::new("go\n").chain(Typing(typed)));
    let (inbox, result) = h.start();
    turn.recv_timeout(LONG).unwrap();
    inbox.signal(Some(15));
    let (code, out, _) = result.recv_timeout(LONG).unwrap();
    assert_eq!(code, 143);
    assert!(out.ends_with("working\n[stopped]\n"), "{out:?}");
}

/// Go: `TestASignalEndsABlockedPrompt`.
#[test]
fn an_ending_signal_ends_a_blocked_prompt() {
    let player = replying("BLOCK"); // the session's name fills the output
    let mut h = Harness::new(&player, None).typed("/session\n");
    *player.session.lock().unwrap() = "BLOCKED".into();
    h.opts.stop_timeout = SHORT;
    let written = h.out.clone();
    let (inbox, result) = h.start();
    let limit = Instant::now() + LONG;
    while !written.text().contains("BLOCKED") {
        assert!(Instant::now() < limit, "nothing was written");
        std::thread::sleep(Duration::from_millis(5));
    }
    inbox.signal(Some(1));
    assert_eq!(result.recv_timeout(LONG).unwrap().0, 129);
    written.release();
}
