//! Ported from Go `internal/openrouter/player_test.go` and `cleanup_test.go`. Each test
//! keeps its Go name in snake case.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use super::*;
use crate::gojson::{self, Value};
use crate::openrouter::pyjson;
use crate::players::{
    Context, ERROR, Event, FILE_CHANGED, NOTICE, Options, PERMISSION_REQUESTED, Player as _,
    REASONING_DELTA, SESSION_STARTED, SendError, TEXT_DELTA, TOOL_FINISHED, TOOL_OUTPUT,
    TOOL_STARTED, TURN_COMPLETED, USAGE,
};
use crate::tools::{Arg, Args, ShellError, ToolResult};

// ------------------------------------------------------------------ scripted API

/// One scripted stream element: a chunk (JSON) or an error.
#[derive(Clone)]
enum Item {
    Chunk(String),
    Err(String),
}

/// A JSON string, as Go's `json.Marshal` writes it.
fn q(s: &str) -> String {
    let mut out = String::new();
    gojson::encode_string_compact(s, true, &mut out);
    out
}

fn chunks(objs: &[&str]) -> Vec<Item> {
    objs.iter().map(|o| Item::Chunk((*o).to_owned())).collect()
}

/// Go's `text`: a text answer, then `stop`, then the usage (JSON text) if any.
fn text(value: &str, usage: Option<&str>) -> Vec<Item> {
    let mut out = vec![
        Item::Chunk(format!(
            r#"{{"choices":[{{"delta":{{"content":{}}},"finish_reason":null}}]}}"#,
            q(value)
        )),
        Item::Chunk(r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#.to_owned()),
    ];
    if let Some(usage) = usage {
        out.push(Item::Chunk(format!(r#"{{"choices":[],"usage":{usage}}}"#)));
    }
    out
}

/// Go's `calls`: each call as two fragments (arguments split after five bytes), then
/// `tool_calls`. `args` is the arguments as Go's `json.Marshal` writes them.
fn calls(cs: &[(&str, &str)]) -> Vec<Item> {
    let mut out = Vec::new();
    for (i, (name, args)) in cs.iter().enumerate() {
        let cut = args.len().min(5);
        out.push(Item::Chunk(format!(
            r#"{{"choices":[{{"delta":{{"tool_calls":[{{"function":{{"arguments":{},"name":{}}},"id":"call{i}","index":{i},"type":"function"}}]}},"finish_reason":null}}]}}"#,
            q(&args[..cut]),
            q(name)
        )));
        out.push(Item::Chunk(format!(
            r#"{{"choices":[{{"delta":{{"tool_calls":[{{"function":{{"arguments":{}}},"index":{i}}}]}},"finish_reason":null}}]}}"#,
            q(&args[cut..])
        )));
    }
    out.push(Item::Chunk(
        r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#.to_owned(),
    ));
    out
}

type ModelsFn = Box<dyn Fn() -> Vec<Args> + Send + Sync>;

struct Scripted {
    responses: Mutex<VecDeque<Vec<Item>>>,
    requests: Mutex<Vec<Args>>,
    context: AtomicI64,
    models: Option<ModelsFn>,
}

fn obj<const N: usize>(pairs: [(&str, Arg); N]) -> Args {
    pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

fn num(text: &str) -> Arg {
    Arg::Number(text.to_owned())
}

fn s(v: &str) -> Arg {
    Arg::String(v.to_owned())
}

fn scripted(responses: Vec<Vec<Item>>) -> Arc<Scripted> {
    scripted_with(responses, 32000, None)
}

fn scripted_with(
    responses: Vec<Vec<Item>>,
    context: i64,
    models: Option<ModelsFn>,
) -> Arc<Scripted> {
    Arc::new(Scripted {
        responses: Mutex::new(responses.into()),
        requests: Mutex::new(Vec::new()),
        context: AtomicI64::new(context),
        models,
    })
}

impl Backend for Scripted {
    fn models(&self, _ctx: &Context) -> Result<Vec<Args>, ClientError> {
        if let Some(models) = &self.models {
            return Ok(models());
        }
        let context = self.context.load(Ordering::SeqCst).to_string();
        Ok(vec![obj([
            ("id", s("test/tools")),
            ("context_length", num(&context)),
            ("supported_parameters", Arg::Array(vec![s("tools")])),
            (
                "top_provider",
                Arg::Object(obj([("max_completion_tokens", num("8192"))])),
            ),
        ])])
    }

    fn stream(
        &self,
        ctx: &Context,
        body: &Args,
        f: &mut dyn FnMut(Args) -> Result<(), ClientError>,
    ) -> Result<(), ClientError> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(body.clone());
        let Some(response) = self
            .responses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
        else {
            return Err(Error::new("unexpected model request").into());
        };
        for item in response {
            if ctx.is_cancelled() {
                return Err(ClientError::Cancelled);
            }
            match item {
                Item::Err(message) => return Err(Error::new(message).into()),
                Item::Chunk(raw) => {
                    let Ok(Arg::Object(chunk)) = crate::tools::decode(raw.as_bytes()) else {
                        return Err(Error::new("bad scripted chunk").into());
                    };
                    f(chunk)?;
                }
            }
        }
        Ok(())
    }
}

impl Scripted {
    fn request(&self, i: isize) -> Args {
        let requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        let i = if i < 0 {
            requests.len().checked_add_signed(i)
        } else {
            usize::try_from(i).ok()
        };
        i.and_then(|i| requests.get(i).cloned())
            .unwrap_or_else(|| panic!("no request {i:?}"))
    }

    fn count(&self) -> usize {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

fn messages(req: &Args) -> Vec<Args> {
    match req.get("messages") {
        Some(Arg::Array(items)) => items
            .iter()
            .map(|m| match m {
                Arg::Object(m) => m.clone(),
                other => panic!("message {other:?}"),
            })
            .collect(),
        other => panic!("messages {other:?}"),
    }
}

fn last_message(req: &Args) -> Args {
    messages(req).pop().unwrap_or_else(|| panic!("no messages"))
}

fn str_of<'a>(m: &'a Args, key: &str) -> &'a str {
    match m.get(key) {
        Some(Arg::String(v)) => v,
        _ => "",
    }
}

/// Go's `toJSON` of request parts.
fn arg_json(v: &Arg) -> String {
    pyjson::go_marshal(v).unwrap_or_else(|_| panic!("unencodable"))
}

fn value_json(v: &Value) -> String {
    let mut out = String::new();
    gojson::encode_compact(v, true, &mut out).unwrap_or_else(|_| panic!("unencodable"));
    out
}

// ------------------------------------------------------------------ helpers

fn temp_dir() -> String {
    let mut rand = [0u8; 8];
    let _ = getrandom::fill(&mut rand);
    let name: String = rand.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("orchestra-or-{name}"));
    std::fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("{err}"));
    dir.to_string_lossy().into_owned()
}

fn new_player(root: &str, backend: &Arc<Scripted>, permission: &str) -> Player {
    new_player_steps(root, backend, permission, MAX_STEPS)
}

fn new_player_steps(root: &str, backend: &Arc<Scripted>, permission: &str, steps: usize) -> Player {
    let backend: Arc<dyn Backend> = backend.clone();
    Player::new(
        Options {
            cwd: root.to_owned(),
            model: "test/tools".to_owned(),
            permission: permission.to_owned(),
            session_id: String::new(),
        },
        Config {
            backend: Some(backend),
            max_steps: steps,
        },
    )
    .unwrap_or_else(|err| panic!("{err}"))
}

#[derive(Default)]
struct Recorder {
    events: Vec<Event>,
}

impl Recorder {
    fn of(&self, kind: &str) -> Vec<&Event> {
        self.events.iter().filter(|e| e.kind == kind).collect()
    }

    fn last(&self) -> &Event {
        self.events.last().unwrap_or_else(|| panic!("no events"))
    }
}

fn send(p: &Player, prompt: &str) -> Recorder {
    let mut r = Recorder::default();
    p.send(&Context::new(), prompt, &mut |e| r.events.push(e))
        .unwrap_or_else(|err| panic!("send: {err:?}"));
    r
}

fn stop_reason(e: &Event) -> String {
    if e.kind != TURN_COMPLETED {
        return format!("<not completed: {}>", e.kind);
    }
    e.str("stop_reason").to_owned()
}

fn number(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => *n,
        _ => f64::NAN,
    }
}

fn ok_of(e: &Event) -> Option<bool> {
    match e.data.get("ok") {
        Some(Value::Bool(b)) => Some(*b),
        _ => None,
    }
}

fn exists(root: &str, name: &str) -> bool {
    std::path::Path::new(root).join(name).exists()
}

fn read(root: &str, name: &str) -> String {
    std::fs::read_to_string(std::path::Path::new(root).join(name)).unwrap_or_default()
}

// ------------------------------------------------------------------ tests

#[test]
fn fragmented_calls_edit_then_followup_with_usage() {
    let root = temp_dir();
    let client = scripted(vec![
        calls(&[("write_file", r#"{"content":"hello","path":"a.txt"}"#)]),
        text(
            "written",
            Some(r#"{"completion_tokens":4,"cost":0.002,"prompt_tokens":10}"#),
        ),
        text(
            "hello",
            Some(r#"{"completion_tokens":2,"cost":0.001,"prompt_tokens":12}"#),
        ),
    ]);
    let p = new_player(&root, &client, "");
    let r = send(&p, "write hello");
    assert_eq!(read(&root, "a.txt"), "hello");
    assert!(
        r.events[0].kind == SESSION_STARTED && stop_reason(r.last()) == "end_turn",
        "events {:?}",
        r.events
    );
    let changed = r.of(FILE_CHANGED);
    assert!(
        changed.len() == 1 && changed[0].str("path") == "a.txt" && changed[0].str("kind") == "add",
        "file.changed {changed:?}"
    );
    let result = last_message(&client.request(1));
    assert!(
        str_of(&result, "role") == "tool"
            && str_of(&result, "tool_call_id") == "call0"
            && str_of(&result, "content") == r#"{"ok": true, "output": "File written."}"#,
        "tool result {result:?}"
    );
    let r = send(&p, "what did you write?");
    let usage = &r.of(USAGE)[0].data;
    assert!(
        number(usage.get("session_input_tokens")) == 22.0
            && (number(usage.get("session_cost_usd")) - 0.003).abs() <= 1e-12,
        "usage {usage:?}"
    );
    assert_eq!(
        number(usage.get("input_tokens")),
        12.0,
        "turn usage {usage:?}"
    );
    assert!(r.of(SESSION_STARTED).is_empty(), "session.started repeated");
    let last = client.request(-1);
    assert!(
        arg_json(&last["messages"]).contains("write hello"),
        "history lost"
    );
}

#[test]
fn denied_command_returns_result_to_model_without_execution() {
    let root = temp_dir();
    let client = scripted(vec![
        calls(&[("run_command", r#"{"command":"echo unsafe > denied.txt"}"#)]),
        text("done", None),
    ]);
    let p = new_player(&root, &client, "");
    let mut r = Recorder::default();
    let mut problems = Vec::new();
    p.send(&Context::new(), "run a command", &mut |e| {
        if e.kind == PERMISSION_REQUESTED {
            if e.str("tool") != "run_command" {
                problems.push(format!("tool {}", e.str("tool")));
            }
            // Answered synchronously from inside emit, on send's thread.
            if let Err(err) = p.answer_permission(e.str("request_id"), false) {
                problems.push(format!("answer: {err}"));
            }
            if p.answer_permission(e.str("request_id"), true).is_ok() {
                problems.push("second answer accepted".to_owned());
            }
        }
        r.events.push(e);
    })
    .unwrap_or_else(|err| panic!("{err:?}"));
    assert!(problems.is_empty(), "{problems:?}");
    assert!(!exists(&root, "denied.txt"), "denied command ran");
    assert!(
        str_of(&last_message(&client.request(1)), "content")
            .to_lowercase()
            .contains("denied"),
        "denial not returned to the model"
    );
    assert!(
        ok_of(r.of(TOOL_FINISHED)[0]) == Some(false) && stop_reason(r.last()) == "end_turn",
        "events {:?}",
        r.events
    );
}

#[test]
fn approved_command_streams_output() {
    let root = temp_dir();
    let client = scripted(vec![
        calls(&[("run_command", r#"{"command":"echo approved","timeout":20}"#)]),
        text("done", None),
    ]);
    let p = new_player(&root, &client, "");
    let mut r = Recorder::default();
    let mut input = String::new();
    p.send(&Context::new(), "run", &mut |e| {
        if e.kind == PERMISSION_REQUESTED {
            input = value_json(e.data.get("input").unwrap_or(&Value::Null));
            let _ = p.answer_permission(e.str("request_id"), true);
        }
        r.events.push(e);
    })
    .unwrap_or_else(|err| panic!("{err:?}"));
    assert_eq!(input, r#"{"command":"echo approved","timeout":20}"#);
    let out: String = r.of(TOOL_OUTPUT).iter().map(|e| e.str("chunk")).collect();
    assert!(
        out.contains("approved") && ok_of(r.of(TOOL_FINISHED)[0]) == Some(true),
        "events {:?}",
        r.events
    );
    assert!(
        str_of(&last_message(&client.request(1)), "content").contains(r#""ok": true"#),
        "result not returned"
    );
}

#[test]
fn ask_mode_write_pauses_until_approved() {
    let root = temp_dir();
    let client = scripted(vec![
        calls(&[("write_file", r#"{"content":"yes","path":"ok.txt"}"#)]),
        text("done", None),
    ]);
    let p = new_player(&root, &client, "read-only");
    let mut early = false;
    p.send(&Context::new(), "write", &mut |e| {
        if e.kind == PERMISSION_REQUESTED {
            early |= exists(&root, "ok.txt");
            let _ = p.answer_permission(e.str("request_id"), true);
        }
    })
    .unwrap_or_else(|err| panic!("{err:?}"));
    assert!(!early, "written before approval");
    assert_eq!(read(&root, "ok.txt"), "yes");
}

#[test]
fn permission_answered_from_another_goroutine() {
    let root = temp_dir();
    let client = scripted(vec![
        calls(&[("write_file", r#"{"content":"yes","path":"ok.txt"}"#)]),
        text("done", None),
    ]);
    let p = new_player(&root, &client, "read-only");
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let player = &p;
    std::thread::scope(|scope| {
        scope.spawn(move || {
            if let Ok(id) = rx.recv() {
                let _ = player.answer_permission(&id, true);
            }
        });
        p.send(&Context::new(), "write", &mut |e| {
            if e.kind == PERMISSION_REQUESTED {
                let _ = tx.send(e.str("request_id").to_owned());
            }
        })
        .unwrap_or_else(|err| panic!("{err:?}"));
        drop(tx);
    });
    assert!(exists(&root, "ok.txt"), "approved write did not run");
    assert!(
        p.answer_permission("unknown", true).is_err(),
        "unknown request accepted"
    );
}

#[test]
fn bad_tool_and_escape_are_tool_failures_not_turn_crashes() {
    let client = scripted(vec![
        calls(&[
            ("write_file", r#"{"content":"x","path":"../bad"}"#),
            ("invented", "{}"),
        ]),
        text("done", None),
    ]);
    let r = send(&new_player(&temp_dir(), &client, ""), "try");
    let failed = r
        .of(TOOL_FINISHED)
        .iter()
        .filter(|e| ok_of(e) == Some(false))
        .count();
    assert!(
        failed == 2 && stop_reason(r.last()) == "end_turn",
        "events {:?}",
        r.events
    );
}

#[test]
fn malformed_tool_arguments_are_tool_failures() {
    let client = scripted(vec![
        chunks(&[
            r#"{"choices":[{"delta":{"tool_calls":[{"function":{"arguments":"[1]","name":"read_file"},"id":"c1","index":0}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
        ]),
        text("done", None),
    ]);
    let r = send(&new_player(&temp_dir(), &client, ""), "try");
    let started = r.of(TOOL_STARTED)[0];
    assert!(
        value_json(started.data.get("input").unwrap_or(&Value::Null)) == "{}"
            && ok_of(r.of(TOOL_FINISHED)[0]) == Some(false),
        "events {:?}",
        r.events
    );
    assert!(
        str_of(&last_message(&client.request(1)), "content").contains("must be an object"),
        "argument error not reported to the model"
    );
}

#[test]
fn step_limit_finishes_with_error() {
    let client = scripted(vec![
        calls(&[("list_dir", "{}")]),
        calls(&[("list_dir", "{}")]),
    ]);
    let r = send(&new_player_steps(&temp_dir(), &client, "", 2), "loop");
    assert!(
        client.count() == 2 && stop_reason(r.last()) == "error" && !r.of(ERROR).is_empty(),
        "requests {} events {:?}",
        client.count(),
        r.events
    );
    assert_eq!(
        r.of(ERROR)[0].str("message"),
        "Agent reached the 2-step limit."
    );
}

#[test]
fn stream_failure_does_not_execute_partial_tool_call() {
    let root = temp_dir();
    let mut items = calls(&[("write_file", r#"{"content":"no","path":"bad.txt"}"#)]);
    items.pop();
    items.push(Item::Err("connection lost".to_owned()));
    let r = send(&new_player(&root, &scripted(vec![items]), ""), "try");
    assert!(!exists(&root, "bad.txt"), "partial tool call ran");
    assert_eq!(stop_reason(r.last()), "error", "events {:?}", r.events);
    assert_eq!(r.of(ERROR)[0].str("message"), "connection lost");
}

#[test]
fn malformed_nested_stream_becomes_normalized_error() {
    const MALFORMED: &str = "Malformed OpenRouter response chunk.";
    for (chunk, want) in [
        (r#"{"choices":["invalid"]}"#, MALFORMED),
        (r#"{"choices":[{"delta":"bad"}]}"#, MALFORMED),
        (
            r#"{"choices":[{"delta":{"tool_calls":["bad"]}}]}"#,
            MALFORMED,
        ),
        (r#"{"choices":[{"delta":{"content":5}}]}"#, MALFORMED),
        (r#"{"usage":"x"}"#, MALFORMED),
        // Not in Go's test; Go gives the same texts.
        (r#"{"choices":{"a":1}}"#, MALFORMED),
        (r#"{"choices":[{"finish_reason":1}]}"#, MALFORMED),
        (
            r#"{"choices":[{"delta":{"tool_calls":[{"id":5}]}}]}"#,
            MALFORMED,
        ),
        (
            r#"{"choices":[{"delta":{"tool_calls":[{"function":{"name":1}}]}}]}"#,
            MALFORMED,
        ),
        (
            r#"{"choices":[{"delta":{"reasoning_details":[{"index":[1]}]}}]}"#,
            MALFORMED,
        ),
        (
            r#"{"choices":[{"delta":{"tool_calls":[{"index":99,"function":{}}]}}]}"#,
            "Invalid or excessive tool-call index.",
        ),
        (
            r#"{"choices":[{"delta":{"tool_calls":[{"index":1.0,"function":{}}]}}]}"#,
            "Invalid or excessive tool-call index.",
        ),
        (
            r#"{"choices":[],"usage":{"prompt_tokens":"many"}}"#,
            "Malformed OpenRouter usage.",
        ),
    ] {
        let r = send(
            &new_player(&temp_dir(), &scripted(vec![chunks(&[chunk])]), ""),
            "hi",
        );
        assert!(
            r.of(ERROR).first().map(|e| e.str("message")) == Some(want)
                && stop_reason(r.last()) == "error",
            "{chunk}: events {:?}",
            r.events
        );
    }
}

#[test]
fn missing_or_duplicate_call_identity_is_rejected() {
    let root = temp_dir();
    let dup = chunks(&[
        r#"{"choices":[{"delta":{"tool_calls":[{"function":{"arguments":"{\"path\":\"x\",\"content\":\"1\"}","name":"write_file"},"id":"same","index":0},{"function":{"arguments":"{\"path\":\"y\",\"content\":\"1\"}","name":"write_file"},"id":"same","index":1}]}}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
    ]);
    let r = send(&new_player(&root, &scripted(vec![dup]), ""), "hi");
    assert_eq!(stop_reason(r.last()), "error", "events {:?}", r.events);
    assert!(!exists(&root, "x"), "tool ran");
}

#[test]
fn context_includes_project_instructions() {
    let root = temp_dir();
    std::fs::write(
        std::path::Path::new(&root).join("AGENTS.md"),
        "Use unittest.",
    )
    .unwrap_or_else(|err| panic!("{err}"));
    let client = scripted(vec![text("done", None)]);
    let p = new_player(&root, &client, "");
    send(&p, "hi");
    let system = messages(&client.request(0))[0].clone();
    let system = str_of(&system, "content");
    assert!(
        system.contains("Use unittest.") && system.contains(p.cwd()),
        "system {system:?}"
    );
}

#[test]
fn old_turns_summarized_without_breaking_tool_groups() {
    let client = scripted_with(
        vec![
            text(&"a".repeat(36000), None),
            text("summary of older work", None),
            text("next", None),
        ],
        12000,
        None,
    );
    let p = new_player(&temp_dir(), &client, "");
    send(&p, "first");
    let r = send(&p, "second");
    assert_eq!(client.count(), 3);
    assert!(
        !client.request(1).contains_key("tools"),
        "summary request offered tools"
    );
    assert!(
        arg_json(&client.request(2)["messages"]).contains("summary of older work")
            && !r.of(NOTICE).is_empty(),
        "events {:?}",
        r.events
    );
}

#[test]
fn catalog_output_limit_is_used_instead_of_2048() {
    let client = scripted(vec![text("done", None)]);
    send(&new_player(&temp_dir(), &client, ""), "write a full module");
    assert_eq!(client.request(0).get("max_tokens"), Some(&Arg::Int(8192)));
}

#[test]
fn summary_also_respects_small_model_output_ceiling() {
    let client = scripted_with(
        vec![
            text(&"a".repeat(36000), None),
            text("summary", None),
            text("continued", None),
        ],
        32000,
        Some(Box::new(|| {
            vec![obj([
                ("id", s("test/tools")),
                ("context_length", num("12000")),
                (
                    "top_provider",
                    Arg::Object(obj([("max_completion_tokens", num("256"))])),
                ),
            ])]
        })),
    );
    let p = new_player(&temp_dir(), &client, "");
    send(&p, "first");
    send(&p, "continue");
    assert_eq!(client.request(1).get("max_tokens"), Some(&Arg::Int(256)));
}

#[test]
fn length_recovery_discards_partial_tools_then_accepts_smaller_write() {
    let root = temp_dir();
    let mut truncated = calls(&[(
        "write_file",
        r#"{"content":"never write","path":"partial.txt"}"#,
    )]);
    truncated.pop();
    truncated.push(Item::Chunk(
        r#"{"choices":[{"delta":{},"finish_reason":"length"}]}"#.to_owned(),
    ));
    let client = scripted(vec![
        truncated,
        calls(&[("write_file", r#"{"content":"small","path":"safe.txt"}"#)]),
        text("done", None),
    ]);
    let r = send(&new_player(&root, &client, ""), "write");
    assert!(!exists(&root, "partial.txt"), "partial tool call ran");
    assert_eq!(read(&root, "safe.txt"), "small");
    assert_eq!(stop_reason(r.last()), "end_turn", "events {:?}", r.events);
    assert!(
        str_of(&last_message(&client.request(1)), "content")
            .to_lowercase()
            .contains("split"),
        "no continuation instruction"
    );
    for m in messages(&client.request(1)) {
        assert!(
            !m.contains_key("tool_calls"),
            "truncated tool calls kept in history"
        );
    }
}

#[test]
fn large_instruction_files_fit_fresh_32k_context() {
    let root = temp_dir();
    for name in ["AGENTS.md", "CLAUDE.md"] {
        std::fs::write(
            std::path::Path::new(&root).join(name),
            "Use ordinary project rules. ".repeat(600),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    }
    let client = scripted(vec![text("done", None)]);
    let r = send(&new_player(&root, &client, ""), "hello");
    assert!(
        stop_reason(r.last()) == "end_turn" && client.count() == 1,
        "events {:?}",
        r.events
    );
}

#[test]
fn context_estimate_uses_reported_prompt_tokens() {
    let client = scripted_with(
        vec![
            text("ok", Some(r#"{"prompt_tokens":20000}"#)),
            text("summary", None),
            text("continued", None),
        ],
        24000,
        None,
    );
    let p = new_player(&temp_dir(), &client, "");
    send(&p, "start");
    let r = send(&p, "continue");
    assert!(
        client.count() == 3 && !r.of(NOTICE).is_empty(),
        "requests {} events {:?}",
        client.count(),
        r.events
    );
}

#[test]
fn prompt_measurement_survives_player_eviction_and_restore() {
    let first = scripted_with(
        vec![text("ok", Some(r#"{"prompt_tokens":20000}"#))],
        24000,
        None,
    );
    let original = new_player(&temp_dir(), &first, "");
    send(&original, "start");
    let resumed_client = scripted_with(
        vec![text("summary", None), text("continued", None)],
        24000,
        None,
    );
    let resumed = new_player(&temp_dir(), &resumed_client, "");
    resumed
        .restore_state(original.snapshot_state())
        .unwrap_or_else(|err| panic!("{err}"));
    let r = send(&resumed, "continue");
    assert!(
        resumed_client.count() == 2 && !r.of(NOTICE).is_empty(),
        "requests {} events {:?}",
        resumed_client.count(),
        r.events
    );
}

fn tool_results(req: &Args) -> Vec<String> {
    messages(req)
        .iter()
        .filter(|m| str_of(m, "role") == "tool")
        .map(|m| str_of(m, "content").to_owned())
        .collect()
}

#[test]
fn cancel_pending_permission_preserves_valid_followup_history() {
    let client = scripted(vec![
        calls(&[("run_command", r#"{"command":"echo x"}"#)]),
        text("done", None),
    ]);
    let p = new_player(&temp_dir(), &client, "");
    let ctx = Context::new();
    let mut r = Recorder::default();
    let result = p.send(&ctx, "do it", &mut |e| {
        if e.kind == PERMISSION_REQUESTED {
            ctx.cancel();
        }
        r.events.push(e);
    });
    assert_eq!(result, Err(SendError::Cancelled));
    assert!(
        r.of(TURN_COMPLETED).is_empty(),
        "cancelled turn emitted turn.completed"
    );
    send(&p, "continue");
    let results = tool_results(&client.request(-1));
    assert!(
        results.len() == 1 && results[0].to_lowercase().contains("cancel"),
        "tool results {results:?}"
    );
}

#[test]
fn cancel_during_command_kills_it_and_records_cancellation() {
    let root = temp_dir();
    let command = if cfg!(windows) {
        r#"{"command":"Start-Sleep -Seconds 30"}"#
    } else {
        r#"{"command":"sleep 30"}"#
    };
    let client = scripted(vec![calls(&[("run_command", command)]), text("done", None)]);
    let p = new_player(&root, &client, "full");
    let ctx = Context::new();
    let started = std::time::Instant::now();
    let result = p.send(&ctx, "sleep", &mut |e| {
        if e.kind == TOOL_STARTED {
            let ctx = ctx.clone();
            std::thread::spawn(move || ctx.cancel());
        }
    });
    assert_eq!(result, Err(SendError::Cancelled));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "command not killed"
    );
    send(&p, "continue");
    assert!(
        arg_json(&client.request(-1)["messages"]).contains("Tool cancelled before completion."),
        "cancelled tool result missing"
    );
}

#[test]
fn concurrent_send_is_refused() {
    let client = scripted(vec![
        calls(&[("run_command", r#"{"command":"echo x"}"#)]),
        text("done", None),
    ]);
    let p = new_player(&temp_dir(), &client, "");
    let mut inner = Recorder::default();
    p.send(&Context::new(), "first", &mut |e| {
        if e.kind == PERMISSION_REQUESTED {
            let _ = p.send(&Context::new(), "second", &mut |e| inner.events.push(e));
            let _ = p.answer_permission(e.str("request_id"), false);
        }
    })
    .unwrap_or_else(|err| panic!("{err:?}"));
    assert!(
        inner.events.len() == 2 && stop_reason(inner.last()) == "error",
        "inner events {:?}",
        inner.events
    );
    assert_eq!(
        inner.events[0].str("message"),
        "A turn is already running in this player."
    );
}

fn options(model: &str, permission: &str, session_id: &str) -> Options {
    Options {
        cwd: temp_dir(),
        model: model.to_owned(),
        permission: permission.to_owned(),
        session_id: session_id.to_owned(),
    }
}

fn config(backend: &Arc<Scripted>, max_steps: usize) -> Config {
    let backend: Arc<dyn Backend> = backend.clone();
    Config {
        backend: Some(backend),
        max_steps,
    }
}

#[test]
fn resume_is_explicitly_unsupported_until_session_storage() {
    let backend = scripted(vec![]);
    let err = |r: Result<Player, NewPlayerError>| match r {
        Ok(_) => String::new(),
        Err(err) => err.to_string(),
    };
    assert_eq!(
        err(Player::new(
            options("test/tools", "", "old"),
            config(&backend, MAX_STEPS)
        )),
        "OpenRouter --resume requires durable session storage (Phase 3); use an interactive conversation for now."
    );
    assert_eq!(
        err(Player::new(
            options("", "", ""),
            config(&backend, MAX_STEPS)
        )),
        "OpenRouter requires --model. List tool-capable models with: orchestra models"
    );
    assert_eq!(
        err(Player::new(
            options("m", "bad", ""),
            config(&backend, MAX_STEPS)
        )),
        "permission must be one of [read-only edit full]"
    );
    assert_eq!(
        err(Player::new(options("m", "", ""), config(&backend, 51))),
        "max_steps must be between 1 and 50"
    );
    assert_eq!(
        err(Player::new(options("m", "", ""), config(&backend, 0))),
        "max_steps must be between 1 and 50"
    );
}

#[test]
fn persisted_snapshot_restores_history_usage_without_credentials() {
    let client = scripted(vec![text(
        "remembered",
        Some(r#"{"completion_tokens":2,"cost":0.001,"prompt_tokens":10}"#),
    )]);
    let original = new_player(&temp_dir(), &client, "");
    let rev = original.snapshot_revision();
    send(&original, "remember this");
    assert_ne!(
        original.snapshot_revision(),
        rev,
        "revision unchanged after a turn"
    );
    // Saved and read back as the store does: numbers become f64.
    let encoded = value_json(&Value::Object(original.snapshot_state()));
    let Ok(decoded) = gojson::decode(encoded.as_bytes()) else {
        panic!("snapshot {encoded}");
    };
    let snapshot = into_map(decoded);
    assert!(
        snapshot.len() == 4
            && snapshot.get("history").is_some_and(|h| *h != Value::Null)
            && snapshot
                .get("prompt_measurement")
                .is_some_and(|h| *h != Value::Null),
        "snapshot keys {:?}",
        snapshot.keys()
    );
    assert!(
        !(encoded.contains("key") && encoded.contains("Bearer")),
        "credentials in snapshot"
    );
    let resumed_client = scripted(vec![text("continued", None)]);
    let resumed = new_player(&temp_dir(), &resumed_client, "");
    resumed
        .restore_state(snapshot)
        .unwrap_or_else(|err| panic!("{err}"));
    let r = send(&resumed, "continue");
    assert!(
        arg_json(&Arg::Object(resumed_client.request(0))).contains("remember this"),
        "history not restored"
    );
    assert_eq!(
        number(r.of(USAGE)[0].data.get("session_input_tokens")),
        10.0,
        "usage {:?}",
        r.of(USAGE)[0].data
    );
}

fn vobj<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    Value::Object(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn vs(v: &str) -> Value {
    Value::String(v.to_owned())
}

fn into_map(mut v: Value) -> crate::players::Map {
    match &mut v {
        Value::Object(m) => std::mem::take(m),
        other => panic!("{other:?}"),
    }
}

fn zero_totals() -> Value {
    vobj([
        ("input_tokens", Value::Number(0.0)),
        ("output_tokens", Value::Number(0.0)),
        ("cost_usd", Value::Number(0.0)),
    ])
}

#[test]
fn restore_repairs_unanswered_tools_without_reexecuting() {
    let root = temp_dir();
    let client = scripted(vec![text("done", None)]);
    let p = new_player(&root, &client, "");
    let call = vobj([
        ("id", vs("old")),
        ("type", vs("function")),
        (
            "function",
            vobj([
                ("name", vs("write_file")),
                ("arguments", vs(r#"{"path":"danger","content":"no"}"#)),
            ]),
        ),
    ]);
    p.restore_state(into_map(vobj([
        (
            "history",
            Value::Array(vec![
                vobj([("role", vs("user")), ("content", vs("do something"))]),
                vobj([
                    ("role", vs("assistant")),
                    ("content", Value::Null),
                    ("tool_calls", Value::Array(vec![call])),
                ]),
            ]),
        ),
        ("totals", zero_totals()),
        ("context_length", Value::Number(32000.0)),
    ])))
    .unwrap_or_else(|err| panic!("{err}"));
    send(&p, "continue");
    let results = tool_results(&client.request(0));
    assert!(
        results.len() == 1 && results[0].to_lowercase().contains("interrupted"),
        "results {results:?}"
    );
    assert!(!exists(&root, "danger"), "interrupted tool re-executed");
}

#[test]
fn restore_rejects_invalid_state() {
    let p = new_player(&temp_dir(), &scripted(vec![]), "");
    let good = || {
        into_map(vobj([
            ("history", Value::Array(vec![])),
            ("totals", zero_totals()),
            ("context_length", Value::Null),
        ]))
    };
    type Mutate = fn(&mut crate::players::Map);
    let cases: [(Mutate, &str); 8] = [
        (
            |s| drop(s.remove("totals")),
            "Invalid saved OpenRouter state",
        ),
        (
            |s| drop(s.insert("extra".to_owned(), Value::Number(1.0))),
            "Invalid saved OpenRouter state",
        ),
        (
            |s| {
                s.insert(
                    "history".to_owned(),
                    Value::Array(vec![vobj([("role", vs("system"))])]),
                );
            },
            "Invalid saved conversation",
        ),
        (
            |s| {
                s.insert(
                    "totals".to_owned(),
                    vobj([
                        ("input_tokens", Value::Number(-1.0)),
                        ("output_tokens", Value::Number(0.0)),
                        ("cost_usd", Value::Number(0.0)),
                    ]),
                );
            },
            "Invalid saved usage",
        ),
        (
            |s| {
                s.insert(
                    "totals".to_owned(),
                    vobj([
                        ("input_tokens", Value::Number(0.0)),
                        ("output_tokens", Value::Number(0.0)),
                    ]),
                );
            },
            "Invalid saved usage",
        ),
        (
            |s| drop(s.insert("context_length".to_owned(), Value::Number(0.0))),
            "Invalid saved context limit",
        ),
        (
            |s| {
                s.insert(
                    "prompt_measurement".to_owned(),
                    vobj([
                        ("tokens", Value::Number(1.5)),
                        ("bytes", Value::Number(0.0)),
                    ]),
                );
            },
            "Invalid saved prompt measurement",
        ),
        (
            |s| {
                s.insert(
                    "history".to_owned(),
                    Value::Array(vec![vobj([
                        ("role", vs("assistant")),
                        (
                            "tool_calls",
                            Value::Array(vec![vobj([("id", Value::Number(5.0))])]),
                        ),
                    ])]),
                );
            },
            "Invalid saved tool call",
        ),
    ];
    for (i, (mutate, want)) in cases.into_iter().enumerate() {
        let mut state = good();
        mutate(&mut state);
        assert_eq!(p.restore_state(state), Err(want.to_owned()), "case {i}");
    }
    p.restore_state(good())
        .unwrap_or_else(|err| panic!("good state: {err}"));
}

#[test]
fn reasoning_details_are_merged_into_history() {
    let items = chunks(&[
        r#"{"choices":[{"delta":{"reasoning":"think","reasoning_details":[{"index":0,"text":"a","type":"reasoning.text"}]}}]}"#,
        r#"{"choices":[{"delta":{"content":"hi","reasoning_details":[{"index":0,"signature":"s","text":"b","type":"reasoning.text"}]},"finish_reason":"stop"}]}"#,
    ]);
    let p = new_player(&temp_dir(), &scripted(vec![items]), "");
    let r = send(&p, "hi");
    assert!(
        r.of(REASONING_DELTA).len() == 1 && r.of(TEXT_DELTA).len() == 1,
        "events {:?}",
        r.events
    );
    let state = p.snapshot_state();
    let Some(Value::Array(history)) = state.get("history") else {
        panic!("history {state:?}");
    };
    let Value::Object(assistant) = &history[1] else {
        panic!("assistant {:?}", history[1]);
    };
    let Some(Value::Array(details)) = assistant.get("reasoning_details") else {
        panic!("assistant {assistant:?}");
    };
    let Value::Object(detail) = &details[0] else {
        panic!("detail {details:?}");
    };
    assert!(
        details.len() == 1
            && detail.get("text") == Some(&vs("ab"))
            && detail.get("signature") == Some(&vs("s")),
        "assistant {assistant:?}"
    );
    assert!(
        !assistant.contains_key("reasoning"),
        "reasoning kept alongside reasoning_details"
    );
}

#[test]
fn missing_model_in_catalog_is_turn_error() {
    let client = scripted_with(vec![], 32000, Some(Box::new(Vec::new)));
    let r = send(&new_player(&temp_dir(), &client, ""), "hi");
    assert!(
        stop_reason(r.last()) == "error"
            && r.of(ERROR)[0].str("message").contains("orchestra models"),
        "events {:?}",
        r.events
    );
}

// ------------------------------------------------------------------ cleanup_test.go

/// Go's `unstoppableShell`: fails every command's cleanup.
#[derive(Default)]
struct UnstoppableShell {
    runs: Arc<AtomicUsize>,
}

impl CommandShell for UnstoppableShell {
    fn run(
        &self,
        _cancel: &crate::tools::Cancel,
        _command: &str,
        _timeout: Option<&Arg>,
        _on_output: &mut dyn FnMut(&str),
    ) -> Result<ToolResult, ShellError> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        Err(ShellError::unconfirmed_for_test())
    }

    fn cleanup(&self) -> Result<(), ShellError> {
        if self.runs.load(Ordering::SeqCst) > 0 {
            return Err(ShellError::unconfirmed_for_test());
        }
        Ok(())
    }
}

#[test]
fn failed_command_cleanup_ends_the_turn_and_is_reported() {
    let client = scripted(vec![
        calls(&[
            ("run_command", r#"{"command":"first"}"#),
            ("run_command", r#"{"command":"second"}"#),
        ]),
        text("the model must not be asked again", None),
    ]);
    let mut p = new_player(&temp_dir(), &client, "full");
    assert!(p.cleanup().is_ok(), "before any command");
    let sh = UnstoppableShell::default();
    let runs = sh.runs.clone();
    p.set_shell(Box::new(sh));
    let r = send(&p, "go");
    assert_eq!(
        runs.load(Ordering::SeqCst),
        1,
        "commands ran after the failed cleanup"
    );
    assert_eq!(stop_reason(r.last()), "error", "last event {:?}", r.last());
    assert!(
        r.events
            .iter()
            .all(|e| !e.str("text").contains("must not be asked again")),
        "the model kept working after the failed cleanup"
    );
    assert!(
        matches!(
            p.cleanup(),
            Err(crate::players::CleanupError::Unconfirmed(_))
        ),
        "cleanup"
    );
}

// ------------------------------------------------------------------ numbers

#[test]
fn number_helpers_match_go() {
    assert_eq!(strict_int(&num("12")), Some(12));
    assert_eq!(strict_int(&num("-0")), Some(0));
    assert_eq!(strict_int(&num("1.0")), None);
    assert_eq!(strict_int(&num("1e2")), None);
    assert_eq!(strict_int(&num("99999999999999999999")), None);
    assert_eq!(strict_int(&Arg::Int(7)), Some(7));
    assert_eq!(strict_int(&Arg::Float(7.0)), None);
    assert_eq!(strict_int(&Arg::Bool(true)), None);
    assert_eq!(restore_int(&Arg::Float(7.0)), Some(7));
    assert_eq!(restore_int(&Arg::Float(7.5)), None);
    assert_eq!(restore_int(&Arg::Float(9_007_199_254_740_992.0)), None);
    assert_eq!(number_value(&Arg::Bool(true), true), Some(1.0));
    assert_eq!(number_value(&Arg::Bool(true), false), None);
    assert_eq!(number_value(&num("1e400"), false), None);
    assert_eq!(number_value(&s("1"), true), None);
    assert_eq!(floor_div(-7, 2), -4);
    assert_eq!(floor_div(7, 2), 3);
    assert_eq!(floor_div(-8, 2), -4);
}

#[test]
fn py_int_matches_go() {
    // Measured with Go 1.27.2 (pyInt of decoded catalog values).
    let ok = [
        (num("12000"), 12000),
        (num("99999999999"), 2_147_483_647),
        (num("-99999999999"), -2_147_483_648),
        (num("99999999999999999999"), 2_147_483_647),
        (num("1.9"), 1),
        (num("-1.9"), -1),
        (num("1e3"), 1000),
        (Arg::Bool(true), 1),
        (s(" 42 "), 42),
        (s("+7"), 7),
        (s("99999999999"), 99_999_999_999),
    ];
    for (v, want) in ok {
        assert_eq!(py_int(&v), Ok(want), "{v:?}");
    }
    for v in [
        num("1e400"),
        s("1.5"),
        s("x"),
        s(""),
        Arg::Array(vec![]),
        Arg::Null,
    ] {
        assert_eq!(
            py_int(&v),
            Err("Invalid context_length in the model catalog.".to_owned()),
            "{v:?}"
        );
    }
}

#[test]
fn os_name_is_gos() {
    let want = if cfg!(windows) {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "Darwin"
    } else if cfg!(target_os = "linux") {
        "Linux"
    } else {
        ""
    };
    if !want.is_empty() {
        assert_eq!(os_name(), want);
    }
}

#[test]
fn a_negative_catalog_context_length_is_a_budget_error_like_go() {
    // Measured with Go 1.27.2: no request is made. Go's int arithmetic wraps; Rust must
    // not panic on it.
    for cl in ["-9223372036854775808", "-5", "0"] {
        let client = scripted_with(
            vec![text("done", None)],
            32000,
            Some(Box::new(move || {
                vec![obj([("id", s("test/tools")), ("context_length", s(cl))])]
            })),
        );
        let r = send(&new_player(&temp_dir(), &client, ""), "hi");
        assert_eq!(client.count(), 0, "{cl}");
        assert_eq!(stop_reason(r.last()), "error", "{cl}");
        assert_eq!(
            r.of(ERROR)[0].str("message"),
            "Prompt or project instructions exceed the available context budget.",
            "{cl}"
        );
    }
}

#[test]
fn numbers_past_f64_range_stay_encodable() {
    // Go keeps such numbers as text; Rust events and snapshots hold f64, so they are
    // clamped to the largest finite value rather than becoming unencodable ±Inf.
    for (text, want) in [("1e400", f64::MAX), ("-1e400", -f64::MAX), ("1e-400", 0.0)] {
        let v = arg_to_value(&num(text));
        assert_eq!(v, Value::Number(want), "{text}");
        let mut out = String::new();
        assert!(gojson::encode_compact(&v, true, &mut out).is_ok(), "{text}");
    }
}

#[test]
fn context_arithmetic_wraps_like_go() {
    // Measured with Go 1.27.2: with an output limit, `context_length - reserve` wraps
    // to a large budget, so the turn runs with max_tokens 8192.
    let client = scripted_with(
        vec![text("done", None)],
        32000,
        Some(Box::new(|| {
            vec![obj([
                ("id", s("test/tools")),
                ("context_length", s("-9223372036854775808")),
                (
                    "top_provider",
                    Arg::Object(obj([("max_completion_tokens", num("8192"))])),
                ),
            ])]
        })),
    );
    let r = send(&new_player(&temp_dir(), &client, ""), "hi");
    assert_eq!(stop_reason(r.last()), "end_turn", "events {:?}", r.events);
    assert_eq!(client.count(), 1);
    assert_eq!(client.request(0).get("max_tokens"), Some(&Arg::Int(8192)));
}
