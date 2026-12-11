//! Go: `internal/players/sessionid_test.go` and `images_test.go`, plus the event form.

use super::claude::base64;
use super::*;
use crate::gojson;

/// A 1x1 PNG (Go: `tinyPNG`).
const TINY_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

fn decode_base64(text: &str) -> Vec<u8> {
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bits = 0u32;
    let mut count = 0;
    let mut out = Vec::new();
    for c in text.bytes().filter(|c| *c != b'=') {
        let v = alphabet
            .iter()
            .position(|a| *a == c)
            .unwrap_or_else(|| panic!("bad {c}"));
        bits = (bits << 6) | u32::try_from(v).unwrap_or(0);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push(u8::try_from((bits >> count) & 0xff).unwrap_or(0));
        }
    }
    out
}

pub(crate) struct TempDir(pub std::path::PathBuf);

impl TempDir {
    pub(crate) fn new(tag: &str) -> Self {
        let mut rand = [0u8; 8];
        let _ = getrandom::fill(&mut rand);
        let name: String = rand.iter().map(|b| format!("{b:02x}")).collect();
        let dir = std::env::temp_dir().join(format!("orchestra-players-{tag}-{name}"));
        std::fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("{err}"));
        Self(dir)
    }

    pub(crate) fn path(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_image(dir: &TempDir) -> Image {
    let path = dir.0.join("0123456789abcdef.png");
    std::fs::write(&path, decode_base64(TINY_PNG)).unwrap_or_else(|err| panic!("{err}"));
    Image {
        path: path.to_string_lossy().into_owned(),
        media_type: "image/png".into(),
    }
}

#[test]
fn session_ids_that_reach_argv_must_be_plain() {
    for ok in [
        "01a1d9a8-e58b-7e22-8a89-cbe634014e35",
        "779a99ae-8bc5-428c-9bcb-6c0c54f66d21",
        "abc_123.x:y",
    ] {
        assert!(valid_session_id(ok), "{ok:?} rejected");
    }
    for bad in [
        "",
        "-c",
        "--dangerously-skip-permissions",
        "a b",
        "a&b",
        "x\n",
    ] {
        assert!(!valid_session_id(bad), "{bad:?} accepted");
    }
    assert!(valid_session_id(&"a".repeat(128)) && !valid_session_id(&"a".repeat(129)));
    let opts = Options {
        cwd: ".".into(),
        session_id: "--model=x".into(),
        ..Options::default()
    };
    let err = CliPlayer::new("codex", Box::new(CodexBackend), opts)
        .map(|_| ())
        .err();
    assert_eq!(
        err.map(|e| e.to_string()).as_deref(),
        Some(r#"refusing to resume: saved session id "--model=x" is not a plain id"#)
    );
}

#[test]
fn which_players_accept_images() {
    let dir = TempDir::new("images");
    let opts = Options {
        cwd: dir.path(),
        ..Options::default()
    };
    let accepts = |p: &dyn Player| p.image_sender().is_some_and(ImageSender::accepts_images);
    let claude = new_claude(opts.clone()).unwrap_or_else(|e| panic!("{e}"));
    let exec = new_codex(opts.clone()).unwrap_or_else(|e| panic!("{e}"));
    let agy = new_antigravity(opts.clone()).unwrap_or_else(|e| panic!("{e}"));
    let app = new_codex_app(opts).unwrap_or_else(|e| panic!("{e}"));
    assert!(
        accepts(&claude) && accepts(&app),
        "Claude Code and the Codex app server take images"
    );
    assert!(
        !accepts(&exec) && !accepts(&agy),
        "codex exec and Antigravity are not wired for images"
    );
}

#[test]
fn claude_sends_images_as_one_stream_json_message() {
    let dir = TempDir::new("claude-image");
    let img = write_image(&dir);
    let opts = Options {
        permission: "edit".into(),
        ..Options::default()
    };
    let (argv, stdin) = ClaudeBackend
        .build_image_command("What is wrong here?", std::slice::from_ref(&img), &opts)
        .unwrap_or_else(|e| panic!("{e}"));
    let joined = argv.join(" ");
    assert!(
        joined.contains("--input-format stream-json")
            && joined.contains("--output-format stream-json")
    );
    assert!(!joined.contains(&img.path), "image path leaked into argv");
    let stdin = stdin.unwrap_or_default();
    assert!(stdin.ends_with('\n'));
    let msg = gojson::decode(stdin.as_bytes())
        .ok()
        .and_then(Value::into_object)
        .unwrap_or_default();
    assert_eq!(jsonvalues::as_str(msg.get("type")), "user");
    let content = jsonvalues::list_of(jsonvalues::map_of(&msg, "message"), "content");
    assert_eq!(content.len(), 2);
    let first = jsonvalues::as_map(content.first())
        .cloned()
        .unwrap_or_default();
    assert_eq!(jsonvalues::as_str(first.get("text")), "What is wrong here?");
    let second = jsonvalues::as_map(content.get(1))
        .cloned()
        .unwrap_or_default();
    let src = jsonvalues::map_of(&second, "source");
    assert_eq!(jsonvalues::as_str(src.get("media_type")), "image/png");
    assert_eq!(
        jsonvalues::as_str(src.get("data")),
        base64(&decode_base64(TINY_PNG))
    );
    assert_eq!(base64(&decode_base64(TINY_PNG)), TINY_PNG);
    let gone = Image {
        path: dir.0.join("gone.png").to_string_lossy().into_owned(),
        media_type: String::new(),
    };
    let err = ClaudeBackend
        .build_image_command("x", std::slice::from_ref(&gone), &Options::default())
        .err();
    assert!(err.is_some_and(|e| e.0.starts_with(&format!("open {}: ", gone.path))));
}

#[test]
fn base64_pads_like_go() {
    for (input, want) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
    ] {
        assert_eq!(base64(input.as_bytes()), want);
    }
}

#[test]
fn events_serialize_flat_with_their_type() {
    let e = error_event("boom");
    let mut out = String::new();
    let _ = gojson::encode(&Value::Object(e.to_map()), &mut out);
    assert_eq!(
        out,
        r#"{"kind": "other", "message": "boom", "retryable": false, "type": "error"}"#
    );
    assert_eq!(e.str("message"), "boom");
    assert_eq!(e.str("retryable"), "");
}

/// Go: `TestAwaitSendOnlyLimitsACancelledSend` (`cleanup_test.go`).
#[test]
fn await_send_only_limits_a_cancelled_send() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap_or_else(|err| panic!("{err}"));
    rt.block_on(async {
        let ctx = Context::new();
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            let _ = tx.send(Ok(()));
        });
        let running = await_send(&ctx, rx, std::time::Duration::from_millis(1)).await;
        assert_eq!(running, Ok(()), "a running turn was limited");
        ctx.cancel();
        let (_keep, never) = tokio::sync::oneshot::channel::<Result<(), SendError>>();
        let stuck = await_send(&ctx, never, std::time::Duration::from_millis(30)).await;
        assert_eq!(stuck, Err(SendError::Stuck));
        assert!(stuck.is_err_and(|e| e.is_unconfirmed()));
    });
}

/// Runs `f` on a 1 MiB stack, smaller than tokio's `spawn_blocking` threads (2 MiB).
pub(crate) fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    let joined = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(f)
        .map(std::thread::JoinHandle::join);
    assert!(
        matches!(joined, Ok(Ok(()))),
        "the check failed on a small stack"
    );
}

/// JSON text whose value nests `depth` levels (objects `{"k": ...}` around a string).
pub(crate) fn deep_json(depth: usize) -> String {
    format!("{}\"bottom\"{}", "{\"k\":".repeat(depth), "}".repeat(depth))
}

/// CLI output may nest up to Go's 10000 levels; nothing a player does with it may
/// recurse once per level.
#[test]
fn deep_output_is_handled_on_a_small_stack() {
    on_small_stack(|| {
        let deep = deep_json(9_990);
        let line = format!(
            r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"t1","name":"Bash","input":{deep}}}]}}}}"#
        );
        let obj = gojson::decode(line.as_bytes())
            .ok()
            .and_then(Value::into_object)
            .unwrap_or_default();
        let events = ClaudeMapper::new(".").feed(&obj);
        let started = events.iter().find(|e| e.kind == TOOL_STARTED).cloned();
        let started = started.unwrap_or_else(|| panic!("no tool.started"));
        let copy = started.clone();
        assert!(copy == started);
        assert!(copy.to_map().len() == 4);
        assert!(format!("{copy:?}").contains("bottom"));

        let step = format!(
            r#"{{"event":"step_update","step_update":{{"step_index":1,"step_type":"tool","tool_name":"x","state":"DONE","tool_info":{{"parameters":{deep}}}}}}}"#
        );
        let obj = gojson::decode(step.as_bytes())
            .ok()
            .and_then(Value::into_object)
            .unwrap_or_default();
        let events = AntigravityMapper::new(".").feed(&obj);
        assert!(events.iter().any(|e| e.kind == TOOL_STARTED));

        let value = gojson::decode(deep.as_bytes()).unwrap_or(Value::Null);
        let shown = jsonvalues::go_v(&value);
        assert!(shown.starts_with("map[k:map[k:") && shown.contains("bottom"));
        assert!(jsonvalues::py_str(&value).contains("bottom"));
    });
}

/// Go's `%v` of nested values.
#[test]
fn go_v_writes_nested_values_like_go() {
    let value =
        gojson::decode(br#"{"a":[1,null,"x",{"z":true}],"b":{},"c":[]}"#).unwrap_or(Value::Null);
    assert_eq!(
        jsonvalues::go_v(&value),
        "map[a:[1 <nil> x map[z:true]] b:map[] c:[]]"
    );
}
