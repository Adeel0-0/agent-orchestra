//! Go: `internal/openrouter/player_test.go` and `cleanup_test.go`, with the same
//! scripted backend (no network, no key).

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::gojson;
use crate::openrouter::json::{deep_copy, go_marshal};
use crate::players::Map;
use crate::players::tests::TempDir;

// ------------------------------------------------------------------ scripted API

/// One scripted stream element: a chunk (JSON) or an error (Go: `item`).
#[derive(Clone)]
enum Item {
    Chunk(String),
    Err(ClientError),
}

fn chunks_of(objs: Vec<Arg>) -> Vec<Item> {
    objs.iter()
        .map(|o| Item::Chunk(go_marshal(o).unwrap()))
        .collect()
}

fn choice(delta: Arg, finish: Arg) -> Arg {
    obj([(
        "choices",
        Arg::Array(vec![obj([("delta", delta), ("finish_reason", finish)])]),
    )])
}

/// Go: `text`.
fn text_reply(value: &str, usage: Option<Arg>) -> Vec<Item> {
    let mut objs = vec![
        choice(obj([("content", s(value))]), Arg::Null),
        choice(obj([]), s("stop")),
    ];
    if let Some(usage) = usage {
        objs.push(obj([("choices", Arg::Array(vec![])), ("usage", usage)]));
    }
    chunks_of(objs)
}

/// Go: `calls`, each call's arguments split after 5 bytes.
fn calls(cs: &[(&str, Arg)]) -> Vec<Item> {
    let mut objs = Vec::new();
    for (i, (name, args)) in cs.iter().enumerate() {
        let encoded = go_marshal(args).unwrap();
        let cut = encoded.len().min(5);
        let index = Arg::Int(i64::try_from(i).unwrap());
        objs.push(choice(
            obj([(
                "tool_calls",
                Arg::Array(vec![obj([
                    ("index", index.clone()),
                    ("id", s(format!("call{i}"))),
                    ("type", s("function")),
                    (
                        "function",
                        obj([("name", s(*name)), ("arguments", s(&encoded[..cut]))]),
                    ),
                ])]),
            )]),
            Arg::Null,
        ));
        objs.push(choice(
            obj([(
                "tool_calls",
                Arg::Array(vec![obj([
                    ("index", index),
                    ("function", obj([("arguments", s(&encoded[cut..]))])),
                ])]),
            )]),
            Arg::Null,
        ));
    }
    objs.push(choice(obj([]), s("tool_calls")));
    chunks_of(objs)
}

type Models = Box<dyn Fn() -> Vec<Object> + Send + Sync>;

/// Go: `scripted`.
pub(crate) struct Scripted {
    responses: Mutex<VecDeque<Vec<Item>>>,
    requests: Mutex<Vec<Object>>,
    context: i64,
    models: Option<Models>,
}

impl Scripted {
    fn new(responses: Vec<Vec<Item>>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            requests: Mutex::new(Vec::new()),
            context: 32000,
            models: None,
        }
    }

    fn request(&self, i: isize) -> Object {
        let requests = self.requests.lock().unwrap();
        let at = if i < 0 {
            requests.len().checked_add_signed(i).unwrap()
        } else {
            i.unsigned_abs()
        };
        requests[at].clone()
    }

    fn count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

impl Backend for Scripted {
    fn models(&self, _: &Context) -> Result<Vec<Object>, ClientError> {
        if let Some(models) = &self.models {
            return Ok(models());
        }
        let Arg::Object(model) = obj([
            ("id", s("test/tools")),
            ("context_length", Arg::Number(self.context.to_string())),
            ("supported_parameters", Arg::Array(vec![s("tools")])),
            (
                "top_provider",
                obj([("max_completion_tokens", Arg::Number("8192".into()))]),
            ),
        ]) else {
            unreachable!()
        };
        Ok(vec![model])
    }

    fn stream(
        &self,
        ctx: &Context,
        body: &Object,
        f: &mut dyn FnMut(Object) -> Result<(), ClientError>,
    ) -> Result<(), ClientError> {
        let Some(Arg::Object(copied)) = deep_copy(&Arg::Object(body.clone())) else {
            panic!("body can't be copied");
        };
        self.requests.lock().unwrap().push(copied);
        let Some(response) = self.responses.lock().unwrap().pop_front() else {
            return Err(ClientError::failed("unexpected model request"));
        };
        for item in response {
            if ctx.is_cancelled() {
                return Err(ClientError::Cancelled);
            }
            match item {
                Item::Err(err) => return Err(err),
                Item::Chunk(raw) => {
                    let Ok(Arg::Object(chunk)) = tools::decode(raw.as_bytes()) else {
                        return Err(ClientError::failed("bad scripted chunk"));
                    };
                    f(chunk)?;
                }
            }
        }
        Ok(())
    }
}

fn messages_of(req: &Object) -> Vec<Arg> {
    list_of(req, "messages").to_vec()
}

fn last_message(req: &Object) -> Object {
    as_object(messages_of(req).last()).unwrap().clone()
}

fn content(m: &Object) -> String {
    str_of(m, "content").to_owned()
}

fn to_json(v: &Arg) -> String {
    go_marshal(v).unwrap()
}

// ------------------------------------------------------------------ helpers

fn new_player(root: &str, backend: Arc<Scripted>, permission: &str) -> OpenRouterPlayer {
    new_player_steps(root, backend, permission, MAX_STEPS)
}

fn new_player_steps(
    root: &str,
    backend: Arc<Scripted>,
    permission: &str,
    steps: usize,
) -> OpenRouterPlayer {
    OpenRouterPlayer::new(
        Options {
            cwd: root.to_owned(),
            model: "test/tools".to_owned(),
            permission: permission.to_owned(),
            session_id: String::new(),
            ..Options::default()
        },
        backend,
        steps,
    )
    .unwrap()
}

#[derive(Default)]
struct Recorder(Vec<Event>);

impl Recorder {
    fn of(&self, kind: &str) -> Vec<Event> {
        self.0.iter().filter(|e| e.kind == kind).cloned().collect()
    }

    fn last(&self) -> &Event {
        self.0.last().unwrap()
    }
}

fn send(p: &OpenRouterPlayer, prompt: &str) -> Recorder {
    let mut r = Recorder::default();
    p.send(&Context::new(), prompt, &mut |e| r.0.push(e))
        .unwrap();
    r
}

fn stop_reason(e: &Event) -> String {
    if e.kind != players::TURN_COMPLETED {
        return format!("<not completed: {}>", e.kind);
    }
    e.str("stop_reason").to_owned()
}

fn number(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(f)) => *f,
        _ => 0.0,
    }
}

fn read(root: &str, name: &str) -> String {
    std::fs::read_to_string(Path::new(root).join(name)).unwrap_or_default()
}

fn exists(root: &str, name: &str) -> bool {
    Path::new(root).join(name).exists()
}

fn args<const N: usize>(pairs: [(&str, Arg); N]) -> Arg {
    obj(pairs)
}

// ------------------------------------------------------------------ tests

/// Go: TestFragmentedCallsEditThenFollowupWithUsage.
#[test]
fn fragmented_calls_edit_then_followup_with_usage() {
    let dir = TempDir::new("openrouter");
    let root = dir.path();
    let client = Arc::new(Scripted::new(vec![
        calls(&[(
            "write_file",
            args([("path", s("a.txt")), ("content", s("hello"))]),
        )]),
        text_reply(
            "written",
            Some(args([
                ("prompt_tokens", Arg::Int(10)),
                ("completion_tokens", Arg::Int(4)),
                ("cost", Arg::Float(0.002)),
            ])),
        ),
        text_reply(
            "hello",
            Some(args([
                ("prompt_tokens", Arg::Int(12)),
                ("completion_tokens", Arg::Int(2)),
                ("cost", Arg::Float(0.001)),
            ])),
        ),
    ]));
    let p = new_player(&root, Arc::clone(&client), "");
    let r = send(&p, "write hello");
    assert_eq!(read(&root, "a.txt"), "hello");
    assert_eq!(r.0[0].kind, players::SESSION_STARTED);
    assert_eq!(stop_reason(r.last()), "end_turn");
    let changed = r.of(players::FILE_CHANGED);
    assert!(
        changed.len() == 1 && changed[0].str("path") == "a.txt" && changed[0].str("kind") == "add",
        "{changed:?}"
    );
    let result = last_message(&client.request(1));
    assert_eq!(str_of(&result, "role"), "tool");
    assert_eq!(str_of(&result, "tool_call_id"), "call0");
    assert_eq!(
        content(&result),
        r#"{"ok": true, "output": "File written."}"#
    );

    let r = send(&p, "what did you write?");
    let usage = &r.of(players::USAGE)[0].data;
    assert_eq!(number(usage.get("session_input_tokens")), 22.0);
    assert!((number(usage.get("session_cost_usd")) - 0.003).abs() <= 1e-12);
    assert_eq!(number(usage.get("input_tokens")), 12.0);
    assert!(
        r.of(players::SESSION_STARTED).is_empty(),
        "session.started repeated"
    );
    assert!(
        to_json(&Arg::Array(messages_of(&client.request(-1)))).contains("write hello"),
        "history lost"
    );
}

/// Go: TestDeniedCommandReturnsResultToModelWithoutExecution.
#[test]
fn denied_command_returns_result_to_model_without_execution() {
    let dir = TempDir::new("openrouter");
    let root = dir.path();
    let client = Arc::new(Scripted::new(vec![
        calls(&[(
            "run_command",
            args([("command", s("echo unsafe > denied.txt"))]),
        )]),
        text_reply("done", None),
    ]));
    let p = new_player(&root, Arc::clone(&client), "");
    let mut r = Recorder::default();
    p.send(&Context::new(), "run a command", &mut |e| {
        if e.kind == players::PERMISSION_REQUESTED {
            assert_eq!(e.str("tool"), "run_command");
            // Answered from inside emit, on send's thread.
            p.answer_permission(e.str("request_id"), false).unwrap();
            assert!(
                p.answer_permission(e.str("request_id"), true).is_err(),
                "second answer accepted"
            );
        }
        r.0.push(e);
    })
    .unwrap();
    assert!(!exists(&root, "denied.txt"), "denied command ran");
    assert!(
        content(&last_message(&client.request(1)))
            .to_lowercase()
            .contains("denied")
    );
    assert_eq!(
        r.of(players::TOOL_FINISHED)[0].data.get("ok"),
        Some(&Value::Bool(false))
    );
    assert_eq!(stop_reason(r.last()), "end_turn");
}

/// Go: TestApprovedCommandStreamsOutput.
#[test]
fn approved_command_streams_output() {
    let dir = TempDir::new("openrouter");
    let root = dir.path();
    let client = Arc::new(Scripted::new(vec![
        calls(&[(
            "run_command",
            args([("command", s("echo approved")), ("timeout", Arg::Int(20))]),
        )]),
        text_reply("done", None),
    ]));
    let p = new_player(&root, Arc::clone(&client), "");
    let mut r = Recorder::default();
    p.send(&Context::new(), "run", &mut |e| {
        if e.kind == players::PERMISSION_REQUESTED {
            let mut input = String::new();
            gojson::encode_compact(e.data.get("input").unwrap(), true, &mut input).unwrap();
            assert_eq!(input, r#"{"command":"echo approved","timeout":20}"#);
            let _ = p.answer_permission(e.str("request_id"), true);
        }
        r.0.push(e);
    })
    .unwrap();
    let out: String = r
        .of(players::TOOL_OUTPUT)
        .iter()
        .map(|e| e.str("chunk").to_owned())
        .collect();
    assert!(out.contains("approved"), "{:?}", r.0);
    assert_eq!(
        r.of(players::TOOL_FINISHED)[0].data.get("ok"),
        Some(&Value::Bool(true))
    );
    assert!(content(&last_message(&client.request(1))).contains(r#""ok": true"#));
}

/// Go: TestAskModeWritePausesUntilApproved.
#[test]
fn ask_mode_write_pauses_until_approved() {
    let dir = TempDir::new("openrouter");
    let root = dir.path();
    let client = Arc::new(Scripted::new(vec![
        calls(&[(
            "write_file",
            args([("path", s("ok.txt")), ("content", s("yes"))]),
        )]),
        text_reply("done", None),
    ]));
    let p = new_player(&root, client, "read-only");
    p.send(&Context::new(), "write", &mut |e| {
        if e.kind == players::PERMISSION_REQUESTED {
            assert!(!exists(&root, "ok.txt"), "written before approval");
            let _ = p.answer_permission(e.str("request_id"), true);
        }
    })
    .unwrap();
    assert_eq!(read(&root, "ok.txt"), "yes");
}

/// Go: TestPermissionAnsweredFromAnotherGoroutine.
#[test]
fn permission_answered_from_another_thread() {
    let dir = TempDir::new("openrouter");
    let root = dir.path();
    let client = Arc::new(Scripted::new(vec![
        calls(&[(
            "write_file",
            args([("path", s("ok.txt")), ("content", s("yes"))]),
        )]),
        text_reply("done", None),
    ]));
    let p = new_player(&root, client, "read-only");
    let (ids, received) = std::sync::mpsc::channel::<String>();
    std::thread::scope(|scope| {
        let p = &p;
        scope.spawn(move || {
            if let Ok(id) = received.recv() {
                let _ = p.answer_permission(&id, true);
            }
        });
        p.send(&Context::new(), "write", &mut |e| {
            if e.kind == players::PERMISSION_REQUESTED {
                ids.send(e.str("request_id").to_owned()).unwrap();
            }
        })
        .unwrap();
    });
    assert!(exists(&root, "ok.txt"), "approved write did not run");
    assert!(p.answer_permission("unknown", true).is_err());
}

/// Go: TestBadToolAndEscapeAreToolFailuresNotTurnCrashes.
#[test]
fn bad_tool_and_escape_are_tool_failures_not_turn_crashes() {
    let dir = TempDir::new("openrouter");
    let client = Arc::new(Scripted::new(vec![
        calls(&[
            (
                "write_file",
                args([("path", s("../bad")), ("content", s("x"))]),
            ),
            ("invented", args([])),
        ]),
        text_reply("done", None),
    ]));
    let r = send(&new_player(&dir.path(), client, ""), "try");
    let failed = r
        .of(players::TOOL_FINISHED)
        .iter()
        .filter(|e| e.data.get("ok") == Some(&Value::Bool(false)))
        .count();
    assert_eq!(failed, 2, "{:?}", r.0);
    assert_eq!(stop_reason(r.last()), "end_turn");
}

/// Go: TestMalformedToolArgumentsAreToolFailures.
#[test]
fn malformed_tool_arguments_are_tool_failures() {
    let dir = TempDir::new("openrouter");
    let chunks = chunks_of(vec![
        obj([(
            "choices",
            Arg::Array(vec![obj([(
                "delta",
                obj([(
                    "tool_calls",
                    Arg::Array(vec![obj([
                        ("index", Arg::Int(0)),
                        ("id", s("c1")),
                        (
                            "function",
                            obj([("name", s("read_file")), ("arguments", s("[1]"))]),
                        ),
                    ])]),
                )]),
            )])]),
        )]),
        choice(obj([]), s("tool_calls")),
    ]);
    let client = Arc::new(Scripted::new(vec![chunks, text_reply("done", None)]));
    let r = send(&new_player(&dir.path(), Arc::clone(&client), ""), "try");
    let started = &r.of(players::TOOL_STARTED)[0];
    let mut input = String::new();
    gojson::encode_compact(started.data.get("input").unwrap(), true, &mut input).unwrap();
    assert_eq!(input, "{}");
    assert_eq!(
        r.of(players::TOOL_FINISHED)[0].data.get("ok"),
        Some(&Value::Bool(false))
    );
    assert!(content(&last_message(&client.request(1))).contains("must be an object"));
}

#[test]
fn tool_arguments_are_read_like_gos_decoder() {
    assert!(decode_arguments(r#"{"a":1}"#).is_ok());
    assert!(
        decode_arguments(r#"{"a":1} ]"#).is_ok(),
        "Go's More stops at ]"
    );
    assert_eq!(
        decode_arguments(r#"{"a":1} {}"#),
        Err("Invalid tool arguments: extra data".to_owned())
    );
    assert_eq!(
        decode_arguments("12x"),
        Err("Invalid tool arguments: extra data".to_owned())
    );
    assert_eq!(
        decode_arguments("[1]"),
        Err("Tool arguments must be an object".to_owned())
    );
    assert!(
        decode_arguments("{").is_err_and(|e| e.starts_with("Invalid tool arguments: ")),
        "the rest of the text is not Go's"
    );
}

/// Go: TestStepLimitFinishesWithError.
#[test]
fn step_limit_finishes_with_error() {
    let dir = TempDir::new("openrouter");
    let client = Arc::new(Scripted::new(vec![
        calls(&[("list_dir", args([]))]),
        calls(&[("list_dir", args([]))]),
    ]));
    let r = send(
        &new_player_steps(&dir.path(), Arc::clone(&client), "", 2),
        "loop",
    );
    assert_eq!(client.count(), 2);
    assert_eq!(stop_reason(r.last()), "error");
    assert_eq!(
        r.of(players::ERROR)[0].str("message"),
        "Agent reached the 2-step limit."
    );
}

/// Go: TestStreamFailureDoesNotExecutePartialToolCall.
#[test]
fn stream_failure_does_not_execute_partial_tool_call() {
    let dir = TempDir::new("openrouter");
    let root = dir.path();
    let mut chunks = calls(&[(
        "write_file",
        args([("path", s("bad.txt")), ("content", s("no"))]),
    )]);
    chunks.pop();
    chunks.push(Item::Err(ClientError::failed("connection lost")));
    let r = send(
        &new_player(&root, Arc::new(Scripted::new(vec![chunks])), ""),
        "try",
    );
    assert!(!exists(&root, "bad.txt"), "partial tool call ran");
    assert_eq!(stop_reason(r.last()), "error");
}

/// Go: TestMalformedNestedStreamBecomesNormalizedError.
#[test]
fn malformed_nested_stream_becomes_normalized_error() {
    for chunk in [
        r#"{"choices":["invalid"]}"#,
        r#"{"choices":[{"delta":"bad"}]}"#,
        r#"{"choices":[{"delta":{"tool_calls":["bad"]}}]}"#,
        r#"{"choices":[{"delta":{"content":5}}]}"#,
        r#"{"usage":"x"}"#,
        r#"{"choices":[{"delta":{"tool_calls":[{"index":99,"function":{}}]}}]}"#,
    ] {
        let dir = TempDir::new("openrouter");
        let client = Arc::new(Scripted::new(vec![vec![Item::Chunk(chunk.to_owned())]]));
        let r = send(&new_player(&dir.path(), client, ""), "hi");
        assert!(
            !r.of(players::ERROR).is_empty() && stop_reason(r.last()) == "error",
            "{chunk}: {:?}",
            r.0
        );
    }
}

/// Go: TestMissingOrDuplicateCallIdentityIsRejected.
#[test]
fn missing_or_duplicate_call_identity_is_rejected() {
    let dir = TempDir::new("openrouter");
    let root = dir.path();
    let call = |index: i64, path: &str| {
        obj([
            ("index", Arg::Int(index)),
            ("id", s("same")),
            (
                "function",
                obj([
                    ("name", s("write_file")),
                    (
                        "arguments",
                        s(format!(r#"{{"path":"{path}","content":"1"}}"#)),
                    ),
                ]),
            ),
        ])
    };
    let dup = chunks_of(vec![
        obj([(
            "choices",
            Arg::Array(vec![obj([(
                "delta",
                obj([("tool_calls", Arg::Array(vec![call(0, "x"), call(1, "y")]))]),
            )])]),
        )]),
        choice(obj([]), s("tool_calls")),
    ]);
    let r = send(
        &new_player(&root, Arc::new(Scripted::new(vec![dup])), ""),
        "hi",
    );
    assert_eq!(stop_reason(r.last()), "error");
    assert!(!exists(&root, "x"), "tool ran");
}

/// Go: TestContextIncludesProjectInstructions.
#[test]
fn context_includes_project_instructions() {
    let dir = TempDir::new("openrouter");
    let root = dir.path();
    std::fs::write(Path::new(&root).join("AGENTS.md"), "Use unittest.").unwrap();
    let client = Arc::new(Scripted::new(vec![text_reply("done", None)]));
    let p = new_player(&root, Arc::clone(&client), "");
    send(&p, "hi");
    let system = content(as_object(messages_of(&client.request(0)).first()).unwrap());
    assert!(
        system.contains("Use unittest.") && system.contains(p.cwd()),
        "{system}"
    );
}

/// Go: TestOldTurnsSummarizedWithoutBreakingToolGroups.
#[test]
fn old_turns_summarized_without_breaking_tool_groups() {
    let dir = TempDir::new("openrouter");
    let mut scripted = Scripted::new(vec![
        text_reply(&"a".repeat(36000), None),
        text_reply("summary of older work", None),
        text_reply("next", None),
    ]);
    scripted.context = 12000;
    let client = Arc::new(scripted);
    let p = new_player(&dir.path(), Arc::clone(&client), "");
    send(&p, "first");
    let r = send(&p, "second");
    assert_eq!(client.count(), 3);
    assert!(
        !client.request(1).contains_key("tools"),
        "summary request offered tools"
    );
    assert!(
        to_json(&Arg::Array(messages_of(&client.request(2)))).contains("summary of older work")
    );
    assert!(!r.of(players::NOTICE).is_empty(), "{:?}", r.0);
}

/// Go: TestCatalogOutputLimitIsUsedInsteadOf2048.
#[test]
fn catalog_output_limit_is_used_instead_of_2048() {
    let dir = TempDir::new("openrouter");
    let client = Arc::new(Scripted::new(vec![text_reply("done", None)]));
    send(
        &new_player(&dir.path(), Arc::clone(&client), ""),
        "write a full module",
    );
    assert_eq!(
        client.request(0).get("max_tokens"),
        Some(&Arg::Number("8192".into()))
    );
}

/// Go: TestSummaryAlsoRespectsSmallModelOutputCeiling.
#[test]
fn summary_also_respects_small_model_output_ceiling() {
    let dir = TempDir::new("openrouter");
    let mut scripted = Scripted::new(vec![
        text_reply(&"a".repeat(36000), None),
        text_reply("summary", None),
        text_reply("continued", None),
    ]);
    scripted.models = Some(Box::new(|| {
        let Arg::Object(m) = obj([
            ("id", s("test/tools")),
            ("context_length", Arg::Number("12000".into())),
            (
                "top_provider",
                obj([("max_completion_tokens", Arg::Number("256".into()))]),
            ),
        ]) else {
            unreachable!()
        };
        vec![m]
    }));
    let client = Arc::new(scripted);
    let p = new_player(&dir.path(), Arc::clone(&client), "");
    send(&p, "first");
    send(&p, "continue");
    assert_eq!(
        client.request(1).get("max_tokens"),
        Some(&Arg::Number("256".into()))
    );
}

/// Go: TestLengthRecoveryDiscardsPartialToolsThenAcceptsSmallerWrite.
#[test]
fn length_recovery_discards_partial_tools_then_accepts_smaller_write() {
    let dir = TempDir::new("openrouter");
    let root = dir.path();
    let mut truncated = calls(&[(
        "write_file",
        args([("path", s("partial.txt")), ("content", s("never write"))]),
    )]);
    truncated.pop();
    truncated.extend(chunks_of(vec![choice(obj([]), s("length"))]));
    let client = Arc::new(Scripted::new(vec![
        truncated,
        calls(&[(
            "write_file",
            args([("path", s("safe.txt")), ("content", s("small"))]),
        )]),
        text_reply("done", None),
    ]));
    let r = send(&new_player(&root, Arc::clone(&client), ""), "write");
    assert!(!exists(&root, "partial.txt"), "partial tool call ran");
    assert_eq!(read(&root, "safe.txt"), "small");
    assert_eq!(stop_reason(r.last()), "end_turn");
    assert!(
        content(&last_message(&client.request(1)))
            .to_lowercase()
            .contains("split")
    );
    for m in messages_of(&client.request(1)) {
        assert!(
            !as_object(Some(&m)).unwrap().contains_key("tool_calls"),
            "truncated tool calls kept in history"
        );
    }
}

/// Go: TestLargeInstructionFilesFitFresh32kContext.
#[test]
fn large_instruction_files_fit_fresh_32k_context() {
    let dir = TempDir::new("openrouter");
    let root = dir.path();
    for name in ["AGENTS.md", "CLAUDE.md"] {
        std::fs::write(
            Path::new(&root).join(name),
            "Use ordinary project rules. ".repeat(600),
        )
        .unwrap();
    }
    let client = Arc::new(Scripted::new(vec![text_reply("done", None)]));
    let r = send(&new_player(&root, Arc::clone(&client), ""), "hello");
    assert_eq!(stop_reason(r.last()), "end_turn", "{:?}", r.0);
    assert_eq!(client.count(), 1);
}

/// Go: TestContextEstimateUsesReportedPromptTokens.
#[test]
fn context_estimate_uses_reported_prompt_tokens() {
    let dir = TempDir::new("openrouter");
    let mut scripted = Scripted::new(vec![
        text_reply("ok", Some(args([("prompt_tokens", Arg::Int(20000))]))),
        text_reply("summary", None),
        text_reply("continued", None),
    ]);
    scripted.context = 24000;
    let client = Arc::new(scripted);
    let p = new_player(&dir.path(), Arc::clone(&client), "");
    send(&p, "start");
    let r = send(&p, "continue");
    assert_eq!(client.count(), 3);
    assert!(!r.of(players::NOTICE).is_empty(), "{:?}", r.0);
}

/// Go: TestPromptMeasurementSurvivesPlayerEvictionAndRestore.
#[test]
fn prompt_measurement_survives_player_eviction_and_restore() {
    let dir = TempDir::new("openrouter");
    let mut first = Scripted::new(vec![text_reply(
        "ok",
        Some(args([("prompt_tokens", Arg::Int(20000))])),
    )]);
    first.context = 24000;
    let original = new_player(&dir.path(), Arc::new(first), "");
    send(&original, "start");
    let mut resumed_client = Scripted::new(vec![
        text_reply("summary", None),
        text_reply("continued", None),
    ]);
    resumed_client.context = 24000;
    let resumed_client = Arc::new(resumed_client);
    let other = TempDir::new("openrouter");
    let resumed = new_player(&other.path(), Arc::clone(&resumed_client), "");
    resumed.restore_state(original.snapshot_state()).unwrap();
    let r = send(&resumed, "continue");
    assert_eq!(resumed_client.count(), 2);
    assert!(!r.of(players::NOTICE).is_empty(), "{:?}", r.0);
}

fn tool_results(req: &Object) -> Vec<Object> {
    messages_of(req)
        .iter()
        .filter_map(|m| as_object(Some(m)))
        .filter(|m| str_of(m, "role") == "tool")
        .cloned()
        .collect()
}

/// Go: TestCancelPendingPermissionPreservesValidFollowupHistory.
#[test]
fn cancel_pending_permission_preserves_valid_followup_history() {
    let dir = TempDir::new("openrouter");
    let client = Arc::new(Scripted::new(vec![
        calls(&[("run_command", args([("command", s("echo x"))]))]),
        text_reply("done", None),
    ]));
    let p = new_player(&dir.path(), Arc::clone(&client), "");
    let ctx = Context::new();
    let mut r = Recorder::default();
    let err = p.send(&ctx, "do it", &mut |e| {
        if e.kind == players::PERMISSION_REQUESTED {
            ctx.cancel();
        }
        r.0.push(e);
    });
    assert_eq!(err, Err(SendError::Cancelled));
    assert!(
        r.of(players::TURN_COMPLETED).is_empty(),
        "a cancelled turn emitted turn.completed"
    );
    send(&p, "continue");
    let results = tool_results(&client.request(-1));
    assert_eq!(results.len(), 1, "{results:?}");
    assert!(content(&results[0]).to_lowercase().contains("cancel"));
}

/// Go: TestCancelDuringCommandKillsItAndRecordsCancellation.
#[test]
fn cancel_during_command_kills_it_and_records_cancellation() {
    let dir = TempDir::new("openrouter");
    let command = if cfg!(windows) {
        "Start-Sleep -Seconds 30"
    } else {
        "sleep 30"
    };
    let client = Arc::new(Scripted::new(vec![
        calls(&[("run_command", args([("command", s(command))]))]),
        text_reply("done", None),
    ]));
    let p = new_player(&dir.path(), Arc::clone(&client), "full");
    let ctx = Context::new();
    let started = std::time::Instant::now();
    let err = p.send(&ctx, "sleep", &mut |e| {
        if e.kind == players::TOOL_STARTED {
            let ctx = ctx.clone();
            std::thread::spawn(move || ctx.cancel());
        }
    });
    assert_eq!(err, Err(SendError::Cancelled));
    assert!(started.elapsed() < std::time::Duration::from_secs(20));
    send(&p, "continue");
    assert!(
        to_json(&Arg::Array(messages_of(&client.request(-1))))
            .contains("Tool cancelled before completion.")
    );
}

/// Go: TestConcurrentSendIsRefused.
#[test]
fn concurrent_send_is_refused() {
    let dir = TempDir::new("openrouter");
    let client = Arc::new(Scripted::new(vec![
        calls(&[("run_command", args([("command", s("echo x"))]))]),
        text_reply("done", None),
    ]));
    let p = new_player(&dir.path(), client, "");
    p.send(&Context::new(), "first", &mut |e| {
        if e.kind == players::PERMISSION_REQUESTED {
            let mut inner = Recorder::default();
            let _ = p.send(&Context::new(), "second", &mut |e| inner.0.push(e));
            assert_eq!(inner.0.len(), 2, "{:?}", inner.0);
            assert_eq!(stop_reason(inner.last()), "error");
            let _ = p.answer_permission(e.str("request_id"), false);
        }
    })
    .unwrap();
}

/// Go: TestResumeIsExplicitlyUnsupportedUntilSessionStorage.
#[test]
fn resume_is_explicitly_unsupported_until_session_storage() {
    let dir = TempDir::new("openrouter");
    let backend = || -> Arc<dyn Backend> { Arc::new(Scripted::new(vec![])) };
    let opts = |model: &str, permission: &str, session: &str| Options {
        cwd: dir.path(),
        model: model.to_owned(),
        permission: permission.to_owned(),
        session_id: session.to_owned(),
        ..Options::default()
    };
    let err = |o, steps| {
        OpenRouterPlayer::new(o, backend(), steps)
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default()
    };
    assert!(err(opts("test/tools", "", "old"), 50).contains("resume"));
    assert!(err(opts("", "", ""), 50).contains("--model"));
    assert_eq!(
        err(opts("m", "bad", ""), 50),
        "permission must be one of [read-only edit full]"
    );
    assert_eq!(
        err(opts("m", "", ""), 51),
        "max_steps must be between 1 and 50"
    );
    assert_eq!(
        err(opts("m", "", ""), 0),
        "max_steps must be between 1 and 50"
    );
}

/// Go: TestPersistedSnapshotRestoresHistoryUsageWithoutCredentials.
#[test]
fn persisted_snapshot_restores_history_usage_without_credentials() {
    let dir = TempDir::new("openrouter");
    let client = Arc::new(Scripted::new(vec![text_reply(
        "remembered",
        Some(args([
            ("prompt_tokens", Arg::Int(10)),
            ("completion_tokens", Arg::Int(2)),
            ("cost", Arg::Float(0.001)),
        ])),
    )]));
    let original = new_player(&dir.path(), client, "");
    let rev = original.snapshot_revision();
    send(&original, "remember this");
    assert_ne!(
        original.snapshot_revision(),
        rev,
        "revision unchanged after a turn"
    );
    // Through JSON text and back, as the store does.
    let mut raw = String::new();
    gojson::encode_compact(&Value::Object(original.snapshot_state()), true, &mut raw).unwrap();
    let snapshot = gojson::decode(raw.as_bytes())
        .unwrap()
        .into_object()
        .unwrap();
    assert_eq!(
        snapshot.keys().map(String::as_str).collect::<Vec<_>>(),
        ["context_length", "history", "prompt_measurement", "totals"]
    );
    assert!(
        !(raw.contains("key") && raw.contains("Bearer")),
        "credentials in snapshot"
    );
    let resumed_client = Arc::new(Scripted::new(vec![text_reply("continued", None)]));
    let other = TempDir::new("openrouter");
    let resumed = new_player(&other.path(), Arc::clone(&resumed_client), "");
    resumed.restore_state(snapshot).unwrap();
    let r = send(&resumed, "continue");
    assert!(to_json(&Arg::Object(resumed_client.request(0))).contains("remember this"));
    assert_eq!(
        number(r.of(players::USAGE)[0].data.get("session_input_tokens")),
        10.0
    );
}

fn state_of(pairs: Vec<(&str, Value)>) -> Map {
    pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

fn vobj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(state_of(pairs))
}

fn vs(text: &str) -> Value {
    Value::String(text.to_owned())
}

fn zero_totals() -> Value {
    vobj(vec![
        ("input_tokens", Value::Number(0.0)),
        ("output_tokens", Value::Number(0.0)),
        ("cost_usd", Value::Number(0.0)),
    ])
}

/// Go: TestRestoreRepairsUnansweredToolsWithoutReexecuting.
#[test]
fn restore_repairs_unanswered_tools_without_reexecuting() {
    let dir = TempDir::new("openrouter");
    let root = dir.path();
    let client = Arc::new(Scripted::new(vec![text_reply("done", None)]));
    let p = new_player(&root, Arc::clone(&client), "");
    p.restore_state(state_of(vec![
        (
            "history",
            Value::Array(vec![
                vobj(vec![("role", vs("user")), ("content", vs("do something"))]),
                vobj(vec![
                    ("role", vs("assistant")),
                    ("content", Value::Null),
                    (
                        "tool_calls",
                        Value::Array(vec![vobj(vec![
                            ("id", vs("old")),
                            ("type", vs("function")),
                            (
                                "function",
                                vobj(vec![
                                    ("name", vs("write_file")),
                                    ("arguments", vs(r#"{"path":"danger","content":"no"}"#)),
                                ]),
                            ),
                        ])]),
                    ),
                ]),
            ]),
        ),
        ("totals", zero_totals()),
        ("context_length", Value::Number(32000.0)),
    ]))
    .unwrap();
    send(&p, "continue");
    let results = tool_results(&client.request(0));
    assert_eq!(results.len(), 1, "{results:?}");
    assert!(content(&results[0]).to_lowercase().contains("interrupted"));
    assert!(!exists(&root, "danger"), "interrupted tool re-executed");
}

/// Go: TestRestoreRejectsInvalidState.
#[test]
fn restore_rejects_invalid_state() {
    let dir = TempDir::new("openrouter");
    let p = new_player(&dir.path(), Arc::new(Scripted::new(vec![])), "");
    let good = || {
        state_of(vec![
            ("history", Value::Array(vec![])),
            ("totals", zero_totals()),
            ("context_length", Value::Null),
        ])
    };
    type Mutate = fn(&mut Map);
    let cases: [(Mutate, &str); 8] = [
        (
            |s| drop(s.remove("totals")),
            "Invalid saved OpenRouter state",
        ),
        (
            |s| drop(s.insert("extra".into(), Value::Number(1.0))),
            "Invalid saved OpenRouter state",
        ),
        (
            |s| {
                s.insert(
                    "history".into(),
                    Value::Array(vec![vobj(vec![("role", vs("system"))])]),
                );
            },
            "Invalid saved conversation",
        ),
        (
            |s| {
                s.insert(
                    "totals".into(),
                    vobj(vec![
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
                    "totals".into(),
                    vobj(vec![
                        ("input_tokens", Value::Number(0.0)),
                        ("output_tokens", Value::Number(0.0)),
                    ]),
                );
            },
            "Invalid saved usage",
        ),
        (
            |s| drop(s.insert("context_length".into(), Value::Number(0.0))),
            "Invalid saved context limit",
        ),
        (
            |s| {
                s.insert(
                    "prompt_measurement".into(),
                    vobj(vec![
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
                    "history".into(),
                    Value::Array(vec![vobj(vec![
                        ("role", vs("assistant")),
                        (
                            "tool_calls",
                            Value::Array(vec![vobj(vec![("id", Value::Number(5.0))])]),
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
    p.restore_state(good()).unwrap();
}

/// Go: TestReasoningDetailsAreMergedIntoHistory.
#[test]
fn reasoning_details_are_merged_into_history() {
    let dir = TempDir::new("openrouter");
    let detail = |text: &str, signature: Option<&str>| {
        let mut d = Object::from([
            ("index".to_owned(), Arg::Int(0)),
            ("type".to_owned(), s("reasoning.text")),
            ("text".to_owned(), s(text)),
        ]);
        if let Some(sig) = signature {
            d.insert("signature".to_owned(), s(sig));
        }
        Arg::Array(vec![Arg::Object(d)])
    };
    let chunks = chunks_of(vec![
        obj([(
            "choices",
            Arg::Array(vec![obj([(
                "delta",
                obj([
                    ("reasoning", s("think")),
                    ("reasoning_details", detail("a", None)),
                ]),
            )])]),
        )]),
        choice(
            obj([
                ("content", s("hi")),
                ("reasoning_details", detail("b", Some("s"))),
            ]),
            s("stop"),
        ),
    ]);
    let p = new_player(&dir.path(), Arc::new(Scripted::new(vec![chunks])), "");
    let r = send(&p, "hi");
    assert_eq!(r.of(players::REASONING_DELTA).len(), 1);
    assert_eq!(r.of(players::TEXT_DELTA).len(), 1);
    let state = p.snapshot_state();
    let Some(Value::Array(history)) = state.get("history") else {
        panic!("no history");
    };
    let Value::Object(assistant) = &history[1] else {
        panic!("assistant {:?}", history[1]);
    };
    let Some(Value::Array(details)) = assistant.get("reasoning_details") else {
        panic!("assistant {assistant:?}");
    };
    let Value::Object(first) = &details[0] else {
        panic!("details {details:?}");
    };
    assert_eq!(details.len(), 1);
    assert_eq!(first.get("text"), Some(&vs("ab")));
    assert_eq!(first.get("signature"), Some(&vs("s")));
    assert!(
        !assistant.contains_key("reasoning"),
        "reasoning kept alongside details"
    );
}

/// Go: TestMissingModelInCatalogIsTurnError.
#[test]
fn missing_model_in_catalog_is_turn_error() {
    let dir = TempDir::new("openrouter");
    let mut client = Scripted::new(vec![]);
    client.models = Some(Box::new(Vec::new));
    let r = send(&new_player(&dir.path(), Arc::new(client), ""), "hi");
    assert_eq!(stop_reason(r.last()), "error");
    assert!(
        r.of(players::ERROR)[0]
            .str("message")
            .contains("orchestra models")
    );
}

// ------------------------------------------------------------------ cleanup_test.go

/// Go: `unstoppableShell`, whose every command fails to stop.
#[derive(Default)]
struct UnstoppableShell {
    runs: AtomicUsize,
}

const UNCONFIRMED_TEXT: &str = "could not confirm that all started processes have stopped";

impl CommandShell for UnstoppableShell {
    fn run(
        &self,
        _: &Cancel,
        _: &str,
        _: Option<&Arg>,
        _: &mut dyn FnMut(&str),
    ) -> Result<ToolResult, ShellError> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        Err(ShellError::unconfirmed_for_test(UNCONFIRMED_TEXT))
    }

    fn cleanup(&self) -> Result<(), ShellError> {
        if self.runs.load(Ordering::SeqCst) > 0 {
            return Err(ShellError::unconfirmed_for_test(UNCONFIRMED_TEXT));
        }
        Ok(())
    }
}

/// Go: TestFailedCommandCleanupEndsTheTurnAndIsReported.
#[test]
fn failed_command_cleanup_ends_the_turn_and_is_reported() {
    let dir = TempDir::new("openrouter");
    let client = Arc::new(Scripted::new(vec![
        calls(&[
            ("run_command", args([("command", s("first"))])),
            ("run_command", args([("command", s("second"))])),
        ]),
        text_reply("the model must not be asked again", None),
    ]));
    let mut p = new_player(&dir.path(), client, "full");
    assert_eq!(p.cleanup(), Ok(()));
    let shell = Arc::new(UnstoppableShell::default());
    p.set_shell(Arc::clone(&shell) as Arc<dyn CommandShell>);
    let r = send(&p, "go");
    assert_eq!(
        shell.runs.load(Ordering::SeqCst),
        1,
        "commands ran after the failed cleanup"
    );
    assert_eq!(stop_reason(r.last()), "error");
    for e in &r.0 {
        assert!(
            !e.str("text").contains("must not be asked again"),
            "the model kept working after the failed cleanup"
        );
    }
    assert_eq!(
        p.cleanup(),
        Err(CleanupError::Shell(UNCONFIRMED_TEXT.to_owned()))
    );
}
