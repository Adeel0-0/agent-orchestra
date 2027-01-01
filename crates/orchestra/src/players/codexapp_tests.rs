//! Go: `internal/players/codexapp_test.go` and `TestCodexAppReportsFailedCleanup` in
//! `cleanup_test.go`, with the message shapes recorded from codex-cli 0.166.0.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::super::tests::TempDir;
use super::*;
use crate::players::jsonvalues::{as_map, as_slice};
use crate::players::{ERROR, NOTICE, TURN_COMPLETED};

#[derive(Default)]
struct ServerState {
    /// Server to player lines.
    out: VecDeque<String>,
    /// Player to server messages.
    inbox: VecDeque<Map>,
    killed: bool,
    /// Stops reading stdin: every write blocks until the kill (Go: `stuckServer`).
    stuck: bool,
}

/// Plays `codex app-server` (Go: `fakeAppServer`); the test script reads what the player
/// sends and answers.
#[derive(Default)]
struct FakeServer {
    state: Mutex<ServerState>,
    changed: Condvar,
    stderr: String,
    /// What kill reports.
    kill_unconfirmed: bool,
}

/// How long the fake waits for the player's next message. Long, so a busy CI machine
/// doesn't fail the test; a test that works never waits that long.
const WAIT: Duration = Duration::from_secs(10);

/// How long a turn may run before the test stops the fake and fails.
const TURN_LIMIT: Duration = Duration::from_secs(30);

/// Joins the turn's thread, or stops the fake server after [`TURN_LIMIT`] and fails, so
/// a turn that never ends can't hang the test run.
fn join_within<T>(server: &FakeServer, turn: std::thread::ScopedJoinHandle<'_, T>) -> T {
    let start = Instant::now();
    while !turn.is_finished() {
        if start.elapsed() > TURN_LIMIT {
            let _ = server.kill();
            let _ = turn.join();
            panic!("the turn did not end within {TURN_LIMIT:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    turn.join().unwrap_or_else(|_| panic!("send panicked"))
}

impl FakeServer {
    fn state(&self) -> std::sync::MutexGuard<'_, ServerState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn killed(&self) -> bool {
        self.state().killed
    }

    fn send(&self, msg: &Value) {
        let mut line = String::new();
        let _ = gojson::encode_compact(msg, true, &mut line);
        self.state().out.push_back(line);
        self.changed.notify_all();
    }

    fn next(&self) -> Map {
        let state = self.state();
        let (mut state, _) = self
            .changed
            .wait_timeout_while(state, WAIT, |s| s.inbox.is_empty())
            .unwrap_or_else(PoisonError::into_inner);
        state
            .inbox
            .pop_front()
            .unwrap_or_else(|| panic!("player sent nothing"))
    }

    fn try_next(&self) -> Option<Map> {
        self.state().inbox.pop_front()
    }

    /// The next message from the player, checking its method.
    fn expect(&self, method: &str) -> Map {
        let msg = self.next();
        assert_eq!(as_str(msg.get("method")), method, "player sent {msg:?}");
        msg
    }

    fn reply(&self, req: &Map, result: Value) {
        self.send(&obj([
            ("jsonrpc", text("2.0")),
            ("id", req.get("id").cloned().unwrap_or(Value::Null)),
            ("result", result),
        ]));
    }

    fn notify(&self, method: &str, params: Value) {
        self.send(&obj([
            ("jsonrpc", text("2.0")),
            ("method", text(method)),
            ("params", params),
        ]));
    }

    /// Answers initialize and the thread request; returns the thread request and the
    /// turn/start request.
    fn handshake(&self, thread_method: &str) -> (Map, Map) {
        let init = self.expect("initialize");
        self.reply(
            &init,
            obj([
                ("userAgent", text("fake")),
                ("platformFamily", text("windows")),
            ]),
        );
        self.expect("initialized");
        self.open(thread_method)
    }

    /// Answers the thread request and turn/start, and returns both.
    fn open(&self, thread_method: &str) -> (Map, Map) {
        let thread = self.expect(thread_method);
        // Like real Codex, report the permissions it applied (here: what was asked).
        let params = map_of(&thread, "params");
        let sandbox = match as_str(params.get("sandbox")) {
            "read-only" => "readOnly",
            "workspace-write" => "workspaceWrite",
            "danger-full-access" => "dangerFullAccess",
            _ => "",
        };
        self.reply(
            &thread,
            obj([
                ("thread", obj([("id", text("thread-1"))])),
                ("model", text("gpt-test")),
                (
                    "approvalPolicy",
                    params.get("approvalPolicy").cloned().unwrap_or(Value::Null),
                ),
                ("sandbox", obj([("type", text(sandbox))])),
            ]),
        );
        let turn = self.expect("turn/start");
        self.reply(
            &turn,
            obj([(
                "turn",
                obj([("id", text("turn-1")), ("status", text("inProgress"))]),
            )]),
        );
        (thread, turn)
    }

    fn complete_turn(&self, status: &str, err: &str) {
        let mut turn = data([("id", text("turn-1")), ("status", text(status))]);
        if !err.is_empty() {
            turn.insert("error".into(), obj([("message", text(err))]));
        }
        self.notify(
            "turn/completed",
            obj([
                ("threadId", text("thread-1")),
                ("turn", Value::Object(turn)),
            ]),
        );
    }

    fn stick(&self) {
        self.state().stuck = true;
    }
}

impl RpcConn for FakeServer {
    fn write_line(&self, line: &[u8]) -> Result<(), StreamError> {
        let msg = gojson::decode(line).ok().and_then(Value::into_object);
        let Some(msg) = msg else {
            panic!(
                "player wrote invalid JSON: {}",
                String::from_utf8_lossy(line)
            );
        };
        let mut state = self.state();
        if state.stuck {
            let _killed = self
                .changed
                .wait_while(state, |s| !s.killed)
                .unwrap_or_else(PoisonError::into_inner);
            return Err(StreamError::StdinClosed);
        }
        if !state.killed {
            state.inbox.push_back(msg);
        }
        drop(state);
        self.changed.notify_all();
        Ok(())
    }

    fn lines(&self, f: &mut dyn FnMut(&str) -> bool) -> Result<(), StreamError> {
        loop {
            let line = {
                let state = self.state();
                let mut state = self
                    .changed
                    .wait_while(state, |s| s.out.is_empty() && !s.killed)
                    .unwrap_or_else(PoisonError::into_inner);
                if state.killed {
                    return Ok(());
                }
                state.out.pop_front().unwrap_or_default()
            };
            if !f(&line) {
                return Ok(());
            }
        }
    }

    fn close_stdin(&self) {}

    fn kill(&self) -> Result<(), Unconfirmed> {
        self.state().killed = true;
        self.changed.notify_all();
        if self.kill_unconfirmed {
            return Err(Unconfirmed::plain());
        }
        Ok(())
    }

    fn stderr(&self) -> String {
        self.stderr.clone()
    }
}

/// Stops the fake server when a test's checks fail, so the turn thread ends and the
/// scope can report the failure instead of waiting forever. A turn that ended already
/// is not affected.
struct StopOnFailure<'a>(&'a FakeServer);

impl Drop for StopOnFailure<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = self.0.kill();
        }
    }
}

fn obj<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    Value::Object(data(pairs))
}

fn new_app(opts: Options, server: &Arc<FakeServer>, dir: &TempDir) -> CodexAppPlayer {
    let mut opts = opts;
    if opts.cwd.is_empty() {
        opts.cwd = dir.path();
    }
    let mut p = new_codex_app(opts).unwrap_or_else(|err| panic!("{err}"));
    dial_to(&mut p, server);
    p
}

fn dial_to(p: &mut CodexAppPlayer, server: &Arc<FakeServer>) {
    let server = Arc::clone(server);
    p.set_dial(Arc::new(move |_| {
        Ok(Arc::clone(&server) as Arc<dyn RpcConn>)
    }));
}

/// The events of one turn (Go: `recorder`).
#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<Event>>,
}

impl Recorder {
    fn push(&self, e: Event) {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(e);
    }

    fn kinds(&self) -> String {
        let events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        events
            .iter()
            .map(|e| e.kind.as_str())
            .collect::<Vec<_>>()
            .join(",")
    }

    fn find(&self, kind: &str) -> Option<Event> {
        let events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        events.iter().find(|e| e.kind == kind).cloned()
    }

    /// Waits up to [`WAIT`] for an event of this kind.
    fn wait_for(&self, kind: &str) -> Option<Event> {
        let start = Instant::now();
        while start.elapsed() < WAIT {
            if let Some(e) = self.find(kind) {
                return Some(e);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }
}

fn input_of(e: &Event) -> Map {
    as_map(e.data.get("input")).cloned().unwrap_or_default()
}

#[test]
fn asks_before_a_command_and_runs_it_when_allowed() {
    let (dir, server) = (TempDir::new("app"), Arc::new(FakeServer::default()));
    let p = new_app(Options::default(), &server, &dir);
    let cwd = p.opts().cwd;
    let rec = Recorder::default();
    let cmd = r#""powershell.exe" -Command 'git status --short'"#;
    let result = std::thread::scope(|s| {
        let _stop = StopOnFailure(&server);
        let turn = s.spawn(|| {
            p.send(&Context::new(), "run git status", &mut |e| {
                // Answer from inside emit, as the terminal chat does: must not deadlock.
                if e.kind == PERMISSION_REQUESTED {
                    assert_eq!(p.answer_permission(e.str("request_id"), true), Ok(()));
                }
                rec.push(e);
            })
        });
        let (thread, turn_req) = server.handshake("thread/start");
        let params = map_of(&thread, "params");
        assert_eq!(as_str(params.get("sandbox")), "workspace-write");
        assert_eq!(as_str(params.get("approvalPolicy")), "untrusted");
        assert_eq!(as_str(params.get("cwd")), cwd);
        let input = as_slice(map_of(&turn_req, "params").get("input"));
        assert_eq!(
            as_str(as_map(input.first()).and_then(|m| m.get("text"))),
            "run git status"
        );
        server.notify(
            "item/started",
            obj([(
                "item",
                obj([
                    ("type", text("commandExecution")),
                    ("id", text("exec-1")),
                    ("command", text(cmd)),
                ]),
            )]),
        );
        server.send(&obj([
            ("jsonrpc", text("2.0")),
            ("id", Value::Number(0.0)),
            ("method", text("item/commandExecution/requestApproval")),
            (
                "params",
                obj([
                    ("kind", text("command")),
                    ("threadId", text("thread-1")),
                    ("turnId", text("turn-1")),
                    ("itemId", text("exec-1")),
                    ("startedAtMs", Value::Number(1.0)),
                    ("command", text(cmd)),
                    ("cwd", text(&cwd)),
                ]),
            ),
        ]));
        let answer = server.next();
        assert_eq!(answer.get("id"), Some(&Value::Number(0.0)), "{answer:?}");
        assert_eq!(as_str(map_of(&answer, "result").get("decision")), "accept");
        server.notify(
            "item/commandExecution/outputDelta",
            obj([("itemId", text("exec-1")), ("delta", text("?? a.txt\n"))]),
        );
        server.notify(
            "item/completed",
            obj([(
                "item",
                obj([
                    ("type", text("commandExecution")),
                    ("id", text("exec-1")),
                    ("status", text("completed")),
                    ("exitCode", Value::Number(0.0)),
                ]),
            )]),
        );
        server.notify(
            "item/agentMessage/delta",
            obj([
                ("itemId", text("m1")),
                ("delta", text("Status shows a.txt.")),
            ]),
        );
        server.notify(
            "thread/tokenUsage/updated",
            obj([(
                "tokenUsage",
                obj([(
                    "last",
                    obj([
                        ("inputTokens", Value::Number(100.0)),
                        ("outputTokens", Value::Number(7.0)),
                        ("cachedInputTokens", Value::Number(40.0)),
                    ]),
                )]),
            )]),
        );
        server.complete_turn("completed", "");
        join_within(&server, turn)
    });
    assert_eq!(result, Ok(()));
    assert_eq!(
        rec.kinds(),
        "session.started,tool.started,permission.requested,tool.output,tool.finished,text.delta,usage,turn.completed"
    );
    let perm = rec
        .find(PERMISSION_REQUESTED)
        .unwrap_or_else(|| panic!("no permission"));
    assert_eq!(perm.str("tool"), "run_command");
    assert_eq!(as_str(input_of(&perm).get("command")), cmd);
    let fin = rec
        .find(TOOL_FINISHED)
        .unwrap_or_else(|| panic!("no finish"));
    assert_eq!(fin.data.get("ok"), Some(&Value::Bool(true)));
    let usage = rec.find(USAGE).unwrap_or_else(|| panic!("no usage"));
    assert_eq!(usage.data.get("input_tokens"), Some(&Value::Number(100.0)));
    assert_eq!(usage.data.get("output_tokens"), Some(&Value::Number(7.0)));
    assert_eq!(p.session_id(), "thread-1");
    let started = rec
        .find(SESSION_STARTED)
        .unwrap_or_else(|| panic!("no session"));
    assert_eq!(started.str("model"), "gpt-test");
    assert!(server.killed(), "app server left running after the turn");
}

#[test]
fn declined_change_and_file_events() {
    let (dir, server) = (TempDir::new("app"), Arc::new(FakeServer::default()));
    let p = new_app(Options::default(), &server, &dir);
    let file = std::path::Path::new(&p.opts().cwd)
        .join("notes")
        .join("x.txt");
    let rec = Recorder::default();
    std::thread::scope(|s| {
        let _stop = StopOnFailure(&server);
        let turn = s.spawn(|| p.send(&Context::new(), "edit", &mut |e| rec.push(e)));
        server.handshake("thread/start");
        let change = |status: Option<&str>| {
            let mut item = data([
                ("type", text("fileChange")),
                ("id", text("fc-1")),
                (
                    "changes",
                    Value::Array(vec![obj([
                        ("path", text(file.to_string_lossy())),
                        ("kind", obj([("type", text("add"))])),
                    ])]),
                ),
            ]);
            if let Some(status) = status {
                item.insert("status".into(), text(status));
            }
            obj([("item", Value::Object(item))])
        };
        server.notify("item/started", change(None));
        server.send(&obj([
            ("jsonrpc", text("2.0")),
            ("id", Value::Number(5.0)),
            ("method", text("item/fileChange/requestApproval")),
            (
                "params",
                obj([
                    ("threadId", text("thread-1")),
                    ("turnId", text("turn-1")),
                    ("itemId", text("fc-1")),
                    ("startedAtMs", Value::Number(1.0)),
                ]),
            ),
        ]));
        let perm = rec
            .wait_for(PERMISSION_REQUESTED)
            .unwrap_or_else(|| panic!("no permission"));
        assert_eq!(perm.str("tool"), "edit_file");
        assert_eq!(
            input_of(&perm).get("paths"),
            Some(&Value::Array(vec![text("notes/x.txt")]))
        );
        assert_eq!(p.answer_permission(perm.str("request_id"), false), Ok(()));
        let answer = server.next();
        assert_eq!(answer.get("id"), Some(&Value::Number(5.0)));
        assert_eq!(as_str(map_of(&answer, "result").get("decision")), "decline");
        assert_eq!(
            p.answer_permission(perm.str("request_id"), true),
            Err(PermissionError::NotPending),
            "answered the same request twice"
        );
        // A later, approved change reports the file.
        server.notify("item/completed", change(Some("completed")));
        server.complete_turn("completed", "");
        let _ = join_within(&server, turn);
    });
    let fc = rec
        .find(FILE_CHANGED)
        .unwrap_or_else(|| panic!("no file change"));
    assert_eq!((fc.str("path"), fc.str("kind")), ("notes/x.txt", "add"));
}

#[test]
fn resumes_the_thread_in_read_only_mode() {
    let (dir, server) = (TempDir::new("app"), Arc::new(FakeServer::default()));
    let opts = Options {
        session_id: "thread-1".into(),
        permission: "read-only".into(),
        model: "gpt-x".into(),
        ..Options::default()
    };
    let p = new_app(opts, &server, &dir);
    std::thread::scope(|s| {
        let _stop = StopOnFailure(&server);
        let turn = s.spawn(|| p.send(&Context::new(), "again", &mut |_| {}));
        let (thread, _) = server.handshake("thread/resume");
        let params = map_of(&thread, "params");
        // read-only never asks: Codex could otherwise ask to leave the read-only sandbox.
        assert_eq!(as_str(params.get("threadId")), "thread-1");
        assert_eq!(as_str(params.get("sandbox")), "read-only");
        assert_eq!(as_str(params.get("approvalPolicy")), "never");
        assert_eq!(as_str(params.get("model")), "gpt-x");
        server.complete_turn("completed", "");
        let _ = join_within(&server, turn);
    });
}

/// The options of a session whose thread exists already.
fn resumed(model: &str, effort: &str) -> Options {
    Options {
        session_id: "thread-1".into(),
        permission: "read-only".into(),
        model: model.into(),
        effort: effort.into(),
        ..Options::default()
    }
}

/// Runs a turn against `script`, which plays Codex up to and including turn/start, and
/// returns what `script` returned and the notices of the turn.
fn scripted<T>(opts: Options, script: impl FnOnce(&FakeServer) -> T) -> (T, Option<Event>) {
    let (dir, server) = (TempDir::new("app"), Arc::new(FakeServer::default()));
    let p = new_app(opts, &server, &dir);
    let rec = Recorder::default();
    let got = std::thread::scope(|s| {
        let _stop = StopOnFailure(&server);
        let turn = s.spawn(|| p.send(&Context::new(), "again", &mut |e| rec.push(e)));
        let got = script(&server);
        server.complete_turn("completed", "");
        let _ = join_within(&server, turn);
        got
    });
    (got, rec.find(NOTICE))
}

fn started(server: &FakeServer) {
    let init = server.expect("initialize");
    server.reply(&init, obj([("userAgent", text("fake"))]));
    server.expect("initialized");
}

#[test]
fn a_resumed_thread_gets_the_new_model_and_effort() {
    let ((thread, turn), _) = scripted(resumed("gpt-x", "xhigh"), |server| {
        server.handshake("thread/resume")
    });
    assert_eq!(as_str(map_of(&thread, "params").get("model")), "gpt-x");
    assert_eq!(as_str(map_of(&turn, "params").get("effort")), "xhigh");
    // None chosen, never changed: Codex decides, and is not asked anything else.
    let ((thread, turn), _) = scripted(resumed("", ""), |server| server.handshake("thread/resume"));
    assert!(!map_of(&thread, "params").contains_key("model"));
    assert!(!map_of(&turn, "params").contains_key("effort"));
}

/// Without a model a resumed thread keeps its last one, and with it the last effort. So
/// Codex is asked for its own model, first in the user's settings, then in its list.
#[test]
fn going_back_to_codexs_own_model_names_it() {
    let own = |effort: &str, model: bool, effort_reset: bool| Options {
        model_reset: model,
        effort_reset,
        ..resumed("", effort)
    };
    let config = |model: Value| obj([("config", obj([("model", model)]))]);
    for opts in [
        own("", true, false),
        own("", false, true),
        own("low", true, false),
    ] {
        let effort = opts.effort.clone();
        let ((read, thread, turn), notice) = scripted(opts, |server| {
            started(server);
            let read = server.expect("config/read");
            server.reply(&read, config(text("from-settings")));
            let (thread, turn) = server.open("thread/resume");
            (read, thread, turn)
        });
        assert!(!as_str(map_of(&read, "params").get("cwd")).is_empty());
        assert_eq!(
            as_str(map_of(&thread, "params").get("model")),
            "from-settings"
        );
        assert_eq!(as_str(map_of(&turn, "params").get("effort")), effort);
        assert_eq!(notice, None);
    }
    let ((thread, _), notice) = scripted(own("", true, false), |server| {
        started(server);
        server.reply(&server.expect("config/read"), config(Value::Null));
        let model =
            |id: &str, default: bool| obj([("id", text(id)), ("isDefault", Value::Bool(default))]);
        let list = Value::Array(vec![model("a", false), model("b", true)]);
        server.reply(&server.expect("model/list"), obj([("data", list)]));
        server.open("thread/resume")
    });
    assert_eq!(as_str(map_of(&thread, "params").get("model")), "b");
    assert_eq!(notice, None);
}

/// A Codex that can't say it: the turn goes on, and the user is told.
#[test]
fn an_unknown_own_model_is_said() {
    let opts = Options {
        model_reset: true,
        ..resumed("", "")
    };
    let ((thread, _), notice) = scripted(opts, |server| {
        started(server);
        let read = server.expect("config/read");
        server.send(&obj([
            ("id", read.get("id").cloned().unwrap_or(Value::Null)),
            ("error", obj([("message", text("unknown method"))])),
        ]));
        server.open("thread/resume")
    });
    assert!(!map_of(&thread, "params").contains_key("model"));
    let said = notice.unwrap_or_else(|| panic!("no notice"));
    assert!(said.str("message").contains("keeps the last one"));
}

#[test]
fn refuses_unsupported_server_requests() {
    let (dir, server) = (TempDir::new("app"), Arc::new(FakeServer::default()));
    let p = new_app(
        Options {
            permission: "full".into(),
            ..Options::default()
        },
        &server,
        &dir,
    );
    std::thread::scope(|s| {
        let _stop = StopOnFailure(&server);
        let turn = s.spawn(|| p.send(&Context::new(), "x", &mut |_| {}));
        let (thread, _) = server.handshake("thread/start");
        let params = map_of(&thread, "params");
        assert_eq!(as_str(params.get("approvalPolicy")), "never");
        assert_eq!(as_str(params.get("sandbox")), "danger-full-access");
        server.send(&obj([
            ("jsonrpc", text("2.0")),
            ("id", text("q1")),
            ("method", text("item/tool/requestUserInput")),
            ("params", obj([])),
        ]));
        let answer = server.next();
        assert_eq!(as_str(answer.get("id")), "q1");
        assert!(answer.contains_key("error"), "{answer:?}");
        server.complete_turn("completed", "");
        let _ = join_within(&server, turn);
    });
}

#[test]
fn failed_turn_and_early_exit_become_errors() {
    let (dir, server) = (TempDir::new("app"), Arc::new(FakeServer::default()));
    let p = new_app(Options::default(), &server, &dir);
    let rec = Recorder::default();
    std::thread::scope(|s| {
        let _stop = StopOnFailure(&server);
        let turn = s.spawn(|| p.send(&Context::new(), "x", &mut |e| rec.push(e)));
        server.handshake("thread/start");
        server.complete_turn("failed", "You've hit your usage limit.");
        let _ = join_within(&server, turn);
    });
    let err = rec.find(ERROR).unwrap_or_else(|| panic!("no error"));
    assert!(err.str("message").contains("usage limit"));
    assert_eq!(
        rec.find(TURN_COMPLETED)
            .map(|e| e.str("stop_reason").to_owned())
            .as_deref(),
        Some("error")
    );

    let server2 = Arc::new(FakeServer {
        stderr: "boot failed: config.toml is invalid\n".into(),
        ..FakeServer::default()
    });
    let p2 = new_app(Options::default(), &server2, &dir);
    let rec2 = Recorder::default();
    std::thread::scope(|s| {
        let _stop = StopOnFailure(&server2);
        let turn = s.spawn(|| p2.send(&Context::new(), "x", &mut |e| rec2.push(e)));
        server2.expect("initialize");
        let _ = server2.kill(); // the server dies before answering
        let _ = join_within(&server2, turn);
    });
    let err = rec2.find(ERROR).unwrap_or_else(|| panic!("no error"));
    assert!(
        err.str("message").contains("config.toml is invalid"),
        "{err:?}"
    );
    assert_eq!(rec2.kinds(), "error,turn.completed");
}

#[test]
fn cancel_interrupts_the_turn() {
    let (dir, server) = (TempDir::new("app"), Arc::new(FakeServer::default()));
    let p = new_app(Options::default(), &server, &dir);
    let rec = Recorder::default();
    let ctx = Context::new();
    let result = std::thread::scope(|s| {
        let _stop = StopOnFailure(&server);
        let turn = s.spawn(|| p.send(&ctx, "x", &mut |e| rec.push(e)));
        server.handshake("thread/start");
        // Once this text arrives the player has also read the turn id (sent before it).
        server.notify(
            "item/agentMessage/delta",
            obj([("itemId", text("m1")), ("delta", text("working"))]),
        );
        let _ = rec.wait_for(TEXT_DELTA);
        ctx.cancel();
        let interrupt = server.expect("turn/interrupt");
        let params = map_of(&interrupt, "params");
        assert_eq!(
            (as_str(params.get("threadId")), as_str(params.get("turnId"))),
            ("thread-1", "turn-1")
        );
        join_within(&server, turn)
    });
    assert_eq!(result, Err(SendError::Cancelled));
    assert!(server.killed(), "app server not stopped after cancel");
}

#[test]
fn refuses_to_run_when_codex_ignores_the_permissions() {
    let (dir, server) = (TempDir::new("app"), Arc::new(FakeServer::default()));
    let p = new_app(Options::default(), &server, &dir);
    let rec = Recorder::default();
    std::thread::scope(|s| {
        let _stop = StopOnFailure(&server);
        let turn = s.spawn(|| p.send(&Context::new(), "x", &mut |e| rec.push(e)));
        let init = server.expect("initialize");
        server.reply(&init, obj([]));
        server.expect("initialized");
        let thread = server.expect("thread/start");
        // Codex fell back to a config.toml that allows everything.
        server.reply(
            &thread,
            obj([
                ("thread", obj([("id", text("thread-1"))])),
                ("approvalPolicy", text("never")),
                ("sandbox", obj([("type", text("dangerFullAccess"))])),
            ]),
        );
        let _ = join_within(&server, turn);
    });
    let err = rec.find(ERROR).unwrap_or_else(|| panic!("no error"));
    assert!(
        err.str("message")
            .contains("did not apply the requested permissions"),
        "{err:?}"
    );
    assert!(
        rec.find(SESSION_STARTED).is_none(),
        "turn started despite the wrong permissions"
    );
    assert!(
        server.try_next().is_none(),
        "player sent more after refusing"
    );
}

#[test]
fn declines_write_access_outside_the_project() {
    let (dir, server) = (TempDir::new("app"), Arc::new(FakeServer::default()));
    let p = new_app(Options::default(), &server, &dir);
    let outside = std::path::Path::new(&p.opts().cwd)
        .parent()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    let rec = Recorder::default();
    std::thread::scope(|s| {
        let _stop = StopOnFailure(&server);
        let turn = s.spawn(|| p.send(&Context::new(), "x", &mut |e| rec.push(e)));
        server.handshake("thread/start");
        server.send(&obj([
            ("jsonrpc", text("2.0")),
            ("id", Value::Number(3.0)),
            ("method", text("item/fileChange/requestApproval")),
            (
                "params",
                obj([
                    ("threadId", text("thread-1")),
                    ("turnId", text("turn-1")),
                    ("itemId", text("fc-9")),
                    ("startedAtMs", Value::Number(1.0)),
                    ("grantRoot", text(&outside)),
                ]),
            ),
        ]));
        let answer = server.next();
        assert_eq!(answer.get("id"), Some(&Value::Number(3.0)));
        assert_eq!(as_str(map_of(&answer, "result").get("decision")), "decline");
        server.complete_turn("completed", "");
        let _ = join_within(&server, turn);
    });
    assert!(
        rec.find(PERMISSION_REQUESTED).is_none() && rec.find(NOTICE).is_some(),
        "{}",
        rec.kinds()
    );
}

#[test]
fn approval_ids_differ_between_turns() {
    let dir = TempDir::new("app");
    let mut ids = std::collections::BTreeSet::new();
    let first = Arc::new(FakeServer::default());
    let mut p = new_app(Options::default(), &first, &dir);
    for turn_no in 0..2 {
        let server = if turn_no == 0 {
            Arc::clone(&first)
        } else {
            Arc::new(FakeServer::default())
        };
        dial_to(&mut p, &server);
        let rec = Recorder::default();
        let p = &p;
        std::thread::scope(|s| {
            let _stop = StopOnFailure(&server);
            let turn = s.spawn(|| p.send(&Context::new(), "x", &mut |e| rec.push(e)));
            server.handshake(if turn_no == 0 {
                "thread/start"
            } else {
                "thread/resume"
            });
            // Each app-server process numbers its requests from 0 again.
            server.send(&obj([
                ("jsonrpc", text("2.0")),
                ("id", Value::Number(0.0)),
                ("method", text("item/commandExecution/requestApproval")),
                (
                    "params",
                    obj([
                        ("threadId", text("thread-1")),
                        ("turnId", text("turn-1")),
                        ("itemId", text("e")),
                        ("startedAtMs", Value::Number(1.0)),
                        ("command", text("ls")),
                    ]),
                ),
            ]));
            let perm = rec
                .wait_for(PERMISSION_REQUESTED)
                .unwrap_or_else(|| panic!("no permission request"));
            ids.insert(perm.str("request_id").to_owned());
            let _ = p.answer_permission(perm.str("request_id"), false);
            server.next();
            server.complete_turn("completed", "");
            let _ = join_within(&server, turn);
        });
    }
    assert_eq!(ids.len(), 2, "approval ids repeated across turns: {ids:?}");
}

#[test]
fn cancel_ends_the_turn_even_if_codex_stops_reading() {
    let (dir, server) = (TempDir::new("app"), Arc::new(FakeServer::default()));
    let p = new_app(Options::default(), &server, &dir);
    let rec = Recorder::default();
    let ctx = Context::new();
    std::thread::scope(|s| {
        let _stop = StopOnFailure(&server);
        let turn = s.spawn(|| p.send(&ctx, "x", &mut |e| rec.push(e)));
        server.handshake("thread/start");
        server.notify(
            "item/agentMessage/delta",
            obj([("itemId", text("m1")), ("delta", text("working"))]),
        );
        let _ = rec.wait_for(TEXT_DELTA);
        server.stick();
        let start = Instant::now();
        ctx.cancel();
        while !turn.is_finished() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "Send hung after cancel while Codex was not reading"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            start.elapsed() <= Duration::from_secs(6),
            "cancel took {:?}",
            start.elapsed()
        );
        let _ = join_within(&server, turn);
    });
    assert!(server.killed(), "app server not killed");
}

#[test]
fn reports_failed_cleanup() {
    let dir = TempDir::new("app");
    let server = Arc::new(FakeServer {
        kill_unconfirmed: true,
        ..FakeServer::default()
    });
    let p = new_app(Options::default(), &server, &dir);
    let ctx = Context::new();
    let result = std::thread::scope(|s| {
        let _stop = StopOnFailure(&server);
        let turn = s.spawn(|| p.send(&ctx, "x", &mut |_| {}));
        server.handshake("thread/start");
        ctx.cancel();
        join_within(&server, turn)
    });
    assert_eq!(result, Err(SendError::Cancelled));
    assert!(
        matches!(p.cleanup(), Err(CleanupError::Unconfirmed(_))),
        "{:?}",
        p.cleanup()
    );

    let mut failed = new_app(Options::default(), &Arc::new(FakeServer::default()), &dir);
    failed.set_dial(Arc::new(|_| {
        Err(StartFailure {
            message: crate::runner::UNCONFIRMED.to_owned(),
            unconfirmed: true,
        })
    }));
    assert_eq!(failed.send(&Context::new(), "x", &mut |_| {}), Ok(()));
    assert!(failed.cleanup().is_err(), "cleanup after a failed start");
}

#[test]
fn ids_and_paths_follow_go() {
    assert_eq!(last_non_empty_line("a\n\n b \n\n"), "b");
    assert_eq!(last_non_empty_line(""), "");
    assert_eq!(random_nonce().len(), 8);
    let root = if cfg!(windows) { r"C:\p" } else { "/p" };
    let sep = std::path::MAIN_SEPARATOR;
    assert_eq!(relative_to(root, &format!("{root}{sep}a{sep}b")), "a/b");
    assert_eq!(relative_to(root, "rel"), "rel");
    assert!(inside_folder(root, root) && !inside_folder(root, &format!("{root}x{sep}..{sep}..")));
}

/// Go: `TestCodexAppSendsImagesAsLocalImageInput` (`images_test.go`).
#[test]
fn sends_images_as_local_image_input() {
    let (dir, server) = (TempDir::new("app"), Arc::new(FakeServer::default()));
    let p = new_app(Options::default(), &server, &dir);
    let img = Image {
        path: dir
            .0
            .join("0123456789abcdef.png")
            .to_string_lossy()
            .into_owned(),
        media_type: "image/png".into(),
    };
    let images = std::slice::from_ref(&img);
    std::thread::scope(|s| {
        let _stop = StopOnFailure(&server);
        let turn = s.spawn(|| p.send_with_images(&Context::new(), "look", images, &mut |_| {}));
        let (_, turn_req) = server.handshake("thread/start");
        let input = as_slice(map_of(&turn_req, "params").get("input"));
        assert_eq!(input.len(), 2, "{input:?}");
        let second = as_map(input.get(1)).cloned().unwrap_or_default();
        assert_eq!(as_str(second.get("type")), "localImage");
        assert_eq!(as_str(second.get("path")), img.path);
        server.complete_turn("completed", "");
        let _ = join_within(&server, turn);
    });
}

/// A request id or error message from the app server may nest 10000 levels; the turn
/// runs on a small stack (Go reads it as `any`, Rust must not recurse over it).
#[test]
fn deep_ids_and_error_messages_are_handled_on_a_small_stack() {
    let (dir, server) = (TempDir::new("app"), Arc::new(FakeServer::default()));
    let p = new_app(Options::default(), &server, &dir);
    let deep =
        || gojson::decode(super::super::tests::deep_json(9_990).as_bytes()).unwrap_or(Value::Null);
    let rec = Recorder::default();
    std::thread::scope(|s| {
        let _stop = StopOnFailure(&server);
        let turn = std::thread::Builder::new()
            .stack_size(1 << 20)
            .spawn_scoped(s, || p.send(&Context::new(), "x", &mut |e| rec.push(e)))
            .unwrap_or_else(|err| panic!("{err}"));
        server.handshake("thread/start");
        server.send(&obj([
            ("jsonrpc", text("2.0")),
            ("id", deep()),
            ("method", text("item/tool/requestUserInput")),
            ("params", obj([])),
        ]));
        let answer = server.next();
        assert!(answer.get("id") == Some(&deep()), "the refusal lost the id");
        server.send(&obj([
            ("jsonrpc", text("2.0")),
            ("id", deep()),
            ("method", text("item/commandExecution/requestApproval")),
            ("params", obj([("command", text("ls"))])),
        ]));
        let perm = rec
            .wait_for(PERMISSION_REQUESTED)
            .unwrap_or_else(|| panic!("no permission"));
        assert_eq!(p.answer_permission(perm.str("request_id"), false), Ok(()));
        let answer = server.next();
        assert!(answer.get("id") == Some(&deep()), "the answer lost the id");
        server.complete_turn("completed", "");
        assert_eq!(join_within(&server, turn), Ok(()));
    });

    // The server's error message is shown with Go's %v.
    let server = Arc::new(FakeServer::default());
    let p = new_app(Options::default(), &server, &dir);
    let rec = Recorder::default();
    std::thread::scope(|s| {
        let _stop = StopOnFailure(&server);
        let turn = std::thread::Builder::new()
            .stack_size(1 << 20)
            .spawn_scoped(s, || p.send(&Context::new(), "x", &mut |e| rec.push(e)))
            .unwrap_or_else(|err| panic!("{err}"));
        let init = server.expect("initialize");
        server.send(&obj([
            ("jsonrpc", text("2.0")),
            ("id", init.get("id").cloned().unwrap_or(Value::Null)),
            ("error", obj([("message", deep())])),
        ]));
        assert_eq!(join_within(&server, turn), Ok(()));
    });
    let err = rec.find(ERROR).unwrap_or_else(|| panic!("no error"));
    assert!(
        err.str("message")
            .starts_with("codex app-server initialize failed: map[k:map[k:")
    );
}
/// A turn whose cancel watcher can't start stops the app server at once and fails.
#[test]
fn a_cancel_watcher_that_cannot_start_stops_the_turn() {
    let (dir, server) = (TempDir::new("app"), Arc::new(FakeServer::default()));
    let mut p = new_app(Options::default(), &server, &dir);
    p.set_spawn(|_| Err(std::io::Error::other("no threads left")));
    let rec = Recorder::default();
    let result = std::thread::scope(|s| {
        let _stop = StopOnFailure(&server);
        let turn = s.spawn(|| p.send(&Context::new(), "x", &mut |e| rec.push(e)));
        join_within(&server, turn)
    });
    assert_eq!(result, Ok(()));
    assert_eq!(rec.kinds(), "error,turn.completed");
    let err = rec.find(ERROR).unwrap_or_else(|| panic!("no error"));
    assert!(err.str("message").contains("no threads left"), "{err:?}");
    assert!(server.killed(), "app server left running");
    assert!(
        server.try_next().is_none(),
        "the player talked to a server it could not watch"
    );
}

/// Plays one turn whose messages after the handshake come from `script`.
fn play(script: impl FnOnce(&FakeServer)) -> Recorder {
    let (dir, server) = (TempDir::new("app"), Arc::new(FakeServer::default()));
    let p = new_app(Options::default(), &server, &dir);
    let rec = Recorder::default();
    let result = std::thread::scope(|s| {
        let _stop = StopOnFailure(&server);
        let turn = s.spawn(|| {
            p.send(&Context::new(), "hi", &mut |e| {
                if e.kind == PERMISSION_REQUESTED {
                    assert_eq!(p.answer_permission(e.str("request_id"), true), Ok(()));
                }
                rec.push(e);
            })
        });
        server.handshake("thread/start");
        script(&server);
        join_within(&server, turn)
    });
    assert_eq!(result, Ok(()));
    rec
}

/// A notification's params, from `thread`, with `more` beside the ids.
fn from_thread<const N: usize>(thread: &str, turn: &str, more: [(&str, Value); N]) -> Value {
    let mut params = data([("threadId", text(thread)), ("turnId", text(turn))]);
    params.extend(data(more));
    Value::Object(params)
}

fn turn_note(server: &FakeServer, method: &str, thread: &str, turn: &str, status: &str) {
    server.notify(
        method,
        obj([
            ("threadId", text(thread)),
            ("turn", obj([("id", text(turn)), ("status", text(status))])),
        ]),
    );
}

fn say(server: &FakeServer, thread: &str, turn: &str, words: &str) {
    for method in ["item/agentMessage/delta", "item/reasoning/textDelta"] {
        server.notify(
            method,
            from_thread(
                thread,
                turn,
                [("itemId", text("m")), ("delta", text(words))],
            ),
        );
    }
}

fn spend(server: &FakeServer, thread: &str, turn: &str, tokens: f64) {
    let last = obj([
        ("inputTokens", Value::Number(tokens)),
        ("outputTokens", Value::Number(tokens)),
        ("cachedInputTokens", Value::Number(tokens)),
    ]);
    server.notify(
        "thread/tokenUsage/updated",
        from_thread(thread, turn, [("tokenUsage", obj([("last", last)]))]),
    );
}

/// Codex's helper agents run in threads of their own on the same connection. Their end is
/// not the end of our turn, and their words and tokens are not our agent's.
#[test]
fn a_helper_agent_does_not_end_or_mix_into_the_turn() {
    let rec = play(|server| {
        turn_note(server, "turn/started", "thread-1", "turn-1", "inProgress");
        turn_note(server, "turn/started", "helper", "turn-h", "inProgress");
        say(server, "helper", "turn-h", "helper words");
        spend(server, "helper", "turn-h", 1000.0);
        turn_note(server, "turn/completed", "helper", "turn-h", "failed");
        say(server, "thread-1", "turn-1", "main words");
        spend(server, "thread-1", "turn-1", 5.0);
        turn_note(server, "turn/completed", "thread-1", "turn-1", "completed");
    });
    assert_eq!(
        rec.kinds(),
        "session.started,text.delta,reasoning.delta,usage,turn.completed"
    );
    assert_eq!(rec.find(TEXT_DELTA).unwrap().str("text"), "main words");
    assert_eq!(rec.find(REASONING_DELTA).unwrap().str("text"), "main words");
    let usage = rec.find(USAGE).unwrap();
    for key in ["input_tokens", "output_tokens", "cached_input_tokens"] {
        assert_eq!(usage.data.get(key), Some(&Value::Number(5.0)), "{key}");
    }
    assert_eq!(
        rec.find(TURN_COMPLETED).unwrap().str("stop_reason"),
        "end_turn"
    );
}

/// The end of another turn in our own thread isn't ours either.
#[test]
fn another_turn_of_the_same_thread_does_not_end_ours() {
    let rec = play(|server| {
        turn_note(server, "turn/completed", "thread-1", "turn-0", "failed");
        say(server, "thread-1", "turn-1", "still here");
        server.complete_turn("completed", "");
    });
    assert_eq!(rec.find(TEXT_DELTA).unwrap().str("text"), "still here");
    assert_eq!(
        rec.find(TURN_COMPLETED).unwrap().str("stop_reason"),
        "end_turn"
    );
}

/// What a helper agent asks for, runs and changes belongs to the session: the user has to
/// answer it and see it. Its items may have the same ids as ours.
#[test]
fn a_helper_agents_approvals_commands_and_changes_are_kept() {
    let rec = play(|server| {
        let change = |path: &str, status: &str| {
            obj([
                ("type", text("fileChange")),
                ("id", text("item-1")),
                ("status", text(status)),
                (
                    "changes",
                    Value::Array(vec![obj([
                        ("path", text(path)),
                        ("kind", obj([("type", text("add"))])),
                    ])]),
                ),
            ])
        };
        let note = |method: &str, thread: &str, item: Value| {
            server.notify(method, from_thread(thread, "t", [("item", item)]));
        };
        note("item/started", "helper", change("helper.txt", "inProgress"));
        note("item/started", "thread-1", change("main.txt", "inProgress"));
        server.send(&obj([
            ("jsonrpc", text("2.0")),
            ("id", Value::Number(0.0)),
            ("method", text("item/fileChange/requestApproval")),
            (
                "params",
                from_thread("helper", "turn-h", [("itemId", text("item-1"))]),
            ),
        ]));
        let answer = server.next();
        assert_eq!(as_str(map_of(&answer, "result").get("decision")), "accept");
        note(
            "item/completed",
            "helper",
            change("helper.txt", "completed"),
        );
        server.notify(
            "item/commandExecution/outputDelta",
            from_thread(
                "helper",
                "turn-h",
                [("itemId", text("exec-h")), ("delta", text("out"))],
            ),
        );
        turn_note(server, "turn/completed", "helper", "turn-h", "completed");
        server.complete_turn("completed", "");
    });
    assert_eq!(
        rec.kinds(),
        "session.started,tool.started,tool.started,permission.requested,file.changed,\
         tool.finished,tool.output,usage,turn.completed"
    );
    let asked = input_of(&rec.find(PERMISSION_REQUESTED).unwrap());
    assert_eq!(
        as_slice(asked.get("paths")),
        [text("helper.txt")],
        "the approval names the files of another agent's change"
    );
    assert_eq!(rec.find(FILE_CHANGED).unwrap().str("path"), "helper.txt");
}

/// An error that Codex tries again after, and one that only ends a helper agent, are said
/// but are not errors: an error event marks the whole turn as failed and holds the queue.
#[test]
fn errors_that_do_not_end_the_turn_are_notices() {
    let rec = play(|server| {
        let error = |message: &str| obj([("message", text(message))]);
        server.notify(
            "error",
            from_thread(
                "thread-1",
                "turn-1",
                [
                    ("error", error("Reconnecting... 1/5")),
                    ("willRetry", Value::Bool(true)),
                ],
            ),
        );
        server.notify(
            "error",
            from_thread(
                "helper",
                "turn-h",
                [
                    ("error", error("no such model")),
                    ("willRetry", Value::Bool(false)),
                ],
            ),
        );
        server.complete_turn("completed", "");
    });
    assert_eq!(
        rec.kinds(),
        "session.started,notice,notice,usage,turn.completed"
    );
    let events = rec.events.lock().unwrap();
    assert_eq!(events[1].str("message"), "Reconnecting... 1/5");
    assert_eq!(
        events[2].str("message"),
        "A helper agent of Codex reported an error: no such model"
    );
}

#[test]
fn an_error_without_another_try_stays_an_error() {
    for more in [None, Some(false)] {
        let rec = play(|server| {
            let mut params = data([("error", obj([("message", text("out of credit"))]))]);
            if let Some(retry) = more {
                params.insert("willRetry".into(), Value::Bool(retry));
            }
            server.notify("error", Value::Object(params));
            server.complete_turn("failed", "out of credit");
        });
        assert_eq!(rec.find(ERROR).unwrap().str("message"), "out of credit");
        assert!(rec.find(NOTICE).is_none());
    }
}
