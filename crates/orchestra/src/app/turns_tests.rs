//! The turn routes. Each test names the Go test in `internal/app` it matches.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::super::manager::tests::{ControlledPlayer, factory_of};
use super::super::tests::{Fixture, Reply};
use super::*;
use crate::gojson::{self, Value};
use crate::players::Player;
use crate::store::Session;

const TEST_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

fn png_input() -> String {
    format!(r#"{{"media_type":"image/png","data":"{TEST_PNG}"}}"#)
}

fn json(r: &Reply) -> Value {
    gojson::decode(r.body.as_bytes())
        .unwrap_or_else(|_| panic!("not JSON ({}): {}", r.code, r.body))
}

fn text_field(r: &Reply, key: &str) -> String {
    match &json(r) {
        Value::Object(m) => match m.get(key) {
            Some(Value::String(s)) => s.clone(),
            other => panic!("{key} = {other:?} in {}", r.body),
        },
        other => panic!("not an object: {other:?}"),
    }
}

/// A fixture whose factory hands out `player`; returns it, the project folder (JSON
/// text) and the shared slot.
fn fixture(
    name: &str,
    player: Arc<ControlledPlayer>,
) -> (Fixture, String, Arc<Mutex<Arc<ControlledPlayer>>>) {
    let slot = Arc::new(Mutex::new(player));
    let constructed = Arc::new(Mutex::new(Vec::new()));
    let factory = factory_of(&slot, &constructed);
    let f = Fixture::new(name, |c| c.factory = Some(factory));
    let folder = f.dir.path().join("project");
    std::fs::create_dir_all(&folder).unwrap();
    let mut quoted = String::new();
    gojson::encode_string_compact(&folder.to_string_lossy(), false, &mut quoted);
    (f, quoted, slot)
}

fn post(f: &Fixture, target: &str, body: &str) -> Reply {
    f.call("POST", target, Some(body), &[])
}

fn new_session(f: &Fixture, folder: &str, body: &str) -> String {
    let pid = text_field(
        &post(f, "/api/projects", &format!(r#"{{"path":{folder}}}"#)),
        "id",
    );
    let r = post(f, &format!("/api/projects/{pid}/sessions"), body);
    assert_eq!(r.code, 201, "{}", r.body);
    text_field(&r, "id")
}

fn session(f: &Fixture, sid: &str) -> Session {
    let store = f.app.store_handle();
    super::super::lock_store(&store, |s| s.session(sid)).unwrap()
}

fn eventually(what: &str, cond: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !cond() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Go: `TestAPIMessagesCancelAndPermissionRoutes`.
#[test]
fn api_messages_cancel_and_permission_routes() {
    let player = ControlledPlayer::new();
    *player.permission.lock().unwrap() = true;
    let (f, folder, _) = fixture("turns-routes", Arc::clone(&player));
    let sid = new_session(&f, &folder, "{}");
    let r = post(
        &f,
        &format!("/api/sessions/{sid}/messages"),
        r#"{"prompt":"\n  Explain the parser\nin detail"}"#,
    );
    assert_eq!(
        (r.code, r.body.as_str()),
        (
            202,
            format!(r#"{{"session_id":"{sid}","status":"running"}}"#).as_str()
        )
    );
    assert_eq!(session(&f, &sid).title, "Explain the parser");
    let r = post(
        &f,
        &format!("/api/sessions/{sid}/messages"),
        r#"{"prompt":"again"}"#,
    );
    assert_eq!(r.code, 409, "{}", r.body);
    eventually("permission request", || {
        session(&f, &sid).status == "waiting_permission"
    });
    let target = format!("/api/sessions/{sid}/permissions/approval");
    let r = post(&f, &target, r#"{"allow":"yes"}"#);
    assert_eq!(
        (r.code, r.body.as_str()),
        (400, r#"{"error":"allow must be boolean"}"#)
    );
    let r = post(
        &f,
        &format!("/api/sessions/{sid}/permissions/other"),
        r#"{"allow":true}"#,
    );
    assert_eq!(r.code, 409, "{}", r.body);
    *player.permission.lock().unwrap() = false;
    let r = post(&f, &target, r#"{"allow":true}"#);
    assert_eq!((r.code, r.body.as_str()), (200, r#"{"ok":true}"#));
    f.app.inner.manager.wait(&sid);
    player.proceed.clear();
    post(
        &f,
        &format!("/api/sessions/{sid}/messages"),
        r#"{"prompt":"long"}"#,
    );
    let cancel = format!("/api/sessions/{sid}/cancel");
    let r = post(&f, &cancel, r#"{"confirm_stopped":"no"}"#);
    assert_eq!(
        (r.code, r.body.as_str()),
        (400, r#"{"error":"confirm_stopped must be boolean"}"#)
    );
    let r = f.call("POST", &cancel, None, &[]);
    assert_eq!(
        (r.code, r.body.as_str()),
        (200, r#"{"status":"cancelled"}"#)
    );
    let r = f.call("POST", "/api/sessions/missing/cancel", None, &[]);
    assert_eq!(r.code, 404, "{}", r.body);
    let r = post(&f, "/api/sessions/missing/messages", r#"{"prompt":"x"}"#);
    assert_eq!(r.code, 404, "{}", r.body);
}

/// Go: `TestAPIUnexpectedHandlerErrorIsServerError`.
#[test]
fn api_unexpected_handler_error_is_server_error() {
    let logged = Arc::new(Mutex::new(Vec::<String>::new()));
    let lines = Arc::clone(&logged);
    let f = Fixture::new("turns-defect", |c| {
        c.factory = Some(Arc::new(
            |_: &Session, _: &str| -> Result<Box<dyn Player>, _> {
                Err("implementation defect".into())
            },
        ));
        c.log = Some(Arc::new(move |line: &str| {
            lines.lock().unwrap().push(line.to_owned())
        }));
    });
    let folder = f.dir.path().join("project");
    std::fs::create_dir_all(&folder).unwrap();
    let mut quoted = String::new();
    gojson::encode_string_compact(&folder.to_string_lossy(), false, &mut quoted);
    let sid = new_session(&f, &quoted, "{}");
    let target = format!("/api/sessions/{sid}/messages");
    let r = post(&f, &target, r#"{"prompt":"hi"}"#);
    assert_eq!(r.code, 500, "{}", r.body);
    assert!(!r.body.contains("implementation defect"), "{}", r.body);
    // The failed start released the writer lock, so the error is not sticky.
    let r = post(&f, &target, r#"{"prompt":"hi"}"#);
    assert_eq!(r.code, 500, "{}", r.body);
    let logged = logged.lock().unwrap();
    assert_eq!(
        logged.first().map(String::as_str),
        Some(format!("orchestra app: POST {target} failed: implementation defect").as_str())
    );
}

/// Go: `TestAPIMessagesWithImages`.
#[test]
fn api_messages_with_images() {
    let seeing = ControlledPlayer::seeing();
    seeing.proceed.set();
    let blind = ControlledPlayer::new();
    let (seeing2, blind2) = (Arc::clone(&seeing), Arc::clone(&blind));
    let f = Fixture::new("turns-images", |c| {
        c.factory = Some(Arc::new(move |s: &Session, _: &str| {
            let chosen = if s.player == "claude" {
                &seeing2
            } else {
                &blind2
            };
            let slot = Arc::new(Mutex::new(Arc::clone(chosen)));
            factory_of(&slot, &Arc::new(Mutex::new(Vec::new())))(s, "")
        }));
    });
    let folder = f.dir.path().join("project");
    std::fs::create_dir_all(&folder).unwrap();
    let mut quoted = String::new();
    gojson::encode_string_compact(&folder.to_string_lossy(), false, &mut quoted);
    let blind_sid = new_session(&f, &quoted, r#"{"player":"codex"}"#);
    let body = format!(r#"{{"prompt":"look","images":[{}]}}"#, png_input());
    let r = post(&f, &format!("/api/sessions/{blind_sid}/messages"), &body);
    assert!(
        r.code == 400 && r.body.contains("cannot look at images"),
        "{} {}",
        r.code,
        r.body
    );
    let data = f.dir.path().join("data").join("attachments");
    let count = |sid: &str| std::fs::read_dir(data.join(sid)).map_or(0, Iterator::count);
    assert_eq!(count(&blind_sid), 0, "refused image left on disk");

    let pid = session(&f, &blind_sid).project_id;
    let r = post(
        &f,
        &format!("/api/projects/{pid}/sessions"),
        r#"{"player":"claude"}"#,
    );
    let sid = text_field(&r, "id");
    let body = format!(r#"{{"prompt":"what is this?","images":[{}]}}"#, png_input());
    let r = post(&f, &format!("/api/sessions/{sid}/messages"), &body);
    assert_eq!(r.code, 202, "{}", r.body);
    f.app.inner.manager.wait(&sid);
    let got = seeing.got.lock().unwrap().clone();
    assert!(
        got.len() == 1 && got[0].media_type == "image/png",
        "{got:?}"
    );
    let store = f.app.store_handle();
    let user = super::super::lock_store(&store, |s| s.events(&sid, 0, 10)).unwrap()[0]
        .payload
        .clone();
    let name = std::path::Path::new(&got[0].path)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(
        !user.contains("base64") && user.contains(&format!(r#""name": "{name}""#)),
        "{user}"
    );
    let r = f.get(&format!("/api/sessions/{sid}/attachments/{name}"), &[]);
    assert_eq!((r.code, r.header("Content-Type")), (200, "image/png"));
    assert_eq!(r.header("X-Content-Type-Options"), "nosniff");
    let r = f.get(
        &format!("/api/sessions/{blind_sid}/attachments/{name}"),
        &[],
    );
    assert_eq!(r.code, 404);
}

/// Go: `TestImagesAreNotStoredWhenTheSessionIsBusy`.
#[test]
fn images_are_not_stored_when_the_session_is_busy() {
    let player = ControlledPlayer::new();
    let (f, folder, _) = fixture("turns-busy", Arc::clone(&player));
    let sid = new_session(&f, &folder, "{}");
    let r = post(
        &f,
        &format!("/api/sessions/{sid}/messages"),
        r#"{"prompt":"work"}"#,
    );
    assert_eq!(r.code, 202, "{}", r.body);
    let body = format!(r#"{{"prompt":"and this","images":[{}]}}"#, png_input());
    let r = post(&f, &format!("/api/sessions/{sid}/messages"), &body);
    assert_eq!(r.code, 409, "{}", r.body);
    let folder = f.dir.path().join("data").join("attachments").join(&sid);
    assert_eq!(std::fs::read_dir(folder).map_or(0, Iterator::count), 0);
    player.proceed.set();
    f.app.inner.manager.wait(&sid);
}

/// Go: `TestAMessageRightAfterTheEndOfATurnWaitsForIt` and
/// `TestAnImageRightAfterTheEndOfATurnWaitsForIt`. A message sent as soon as the page was told that
/// the turn ended waits until the server is done with it, with or without images.
#[test]
fn a_message_right_after_the_end_of_a_turn_waits_for_it() {
    let player = ControlledPlayer::seeing();
    let cleaned = player.hold_cleanup();
    player.proceed.set(); // every turn ends at once
    let (f, folder, _) = fixture("turns-settle", Arc::clone(&player));
    let sid = new_session(&f, &folder, "{}");
    let store = f.app.store_handle();
    let ended = || {
        let events = super::super::lock_store(&store, |s| s.events(&sid, 0, 1000)).unwrap();
        events.iter().filter(|e| e.kind == "turn.completed").count()
    };
    let with_image = format!(r#"{{"prompt":"look","images":[{}]}}"#, png_input());
    let bodies = [r#"{"prompt":"one"}"#, r#"{"prompt":"two"}"#, &with_image];
    for (turns, body) in bodies.into_iter().enumerate() {
        let r = post(&f, &format!("/api/sessions/{sid}/messages"), body);
        assert_eq!(r.code, 202, "message {}: {}", turns + 1, r.body);
        eventually("the end of the turn", || ended() > turns);
        assert!(f.app.inner.manager.busy(&sid), "the turn is already over");
        // The agent is done a moment after the next message was sent.
        let cleaned = cleaned.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            let _ = cleaned.send(());
        });
    }
    f.app.inner.manager.wait(&sid);
}

/// Go's `readBody` and `valueOr` on these routes: a cancel without `Content-Type`
/// reads no body; a `null` is not a boolean; unknown fields and a missing prompt are
/// request errors; an idle session's cancel answers its status.
#[test]
fn turn_route_bodies_are_checked_like_go() {
    let player = ControlledPlayer::new();
    let (f, folder, _) = fixture("turns-bodies", player);
    let sid = new_session(&f, &folder, "{}");
    let cancel = format!("/api/sessions/{sid}/cancel");
    let r = f.call("POST", &cancel, Some("not json"), &[("Content-Type", "")]);
    assert_eq!((r.code, r.body.as_str()), (200, r#"{"status":"idle"}"#));
    let r = post(&f, &cancel, r#"{"confirm_stopped":null}"#);
    assert_eq!(r.code, 400, "{}", r.body);
    let r = post(&f, &cancel, r#"{"confirm_stopped":true,"x":1}"#);
    assert_eq!(
        (r.code, r.body.as_str()),
        (400, r#"{"error":"Unexpected request fields"}"#)
    );
    let messages = format!("/api/sessions/{sid}/messages");
    let r = post(&f, &messages, "{}");
    assert_eq!(
        (r.code, r.body.as_str()),
        (
            400,
            r#"{"error":"prompt must contain 1 to 262144 UTF-8 bytes"}"#
        )
    );
    // Go checks the prompt before it looks for the session.
    let r = post(&f, "/api/sessions/missing/messages", r#"{"prompt":7}"#);
    assert_eq!(r.code, 400, "{}", r.body);
    let r = post(
        &f,
        &format!("/api/sessions/{sid}/permissions/%FF"),
        r#"{"allow":true}"#,
    );
    assert_eq!(r.code, 409, "{}", r.body);
}

/// Go's `firstLine` and `truncateRunes`.
#[test]
fn titles_are_the_first_line_cut_to_60_characters() {
    assert_eq!(first_line("a\u{2028}b"), "a");
    assert_eq!(first_line("a\u{b}b"), "a");
    assert_eq!(first_line("ab"), "ab");
    assert_eq!(truncate_runes(&"é".repeat(70), 60), "é".repeat(60));
    assert_eq!(truncate_runes("short", 60), "short");
}

fn patch(f: &Fixture, sid: &str, body: &str) -> Reply {
    f.call("PATCH", &format!("/api/sessions/{sid}"), Some(body), &[])
}

#[test]
fn api_change_session() {
    let (f, folder, _) = fixture("change-routes", ControlledPlayer::new());
    let sid = new_session(
        &f,
        &folder,
        r#"{"player":"claude","model":"opus","effort":"max"}"#,
    );
    let r = patch(
        &f,
        &sid,
        r#"{"model":null,"effort":"low","permission":"read-only","title":"Parser <1>"}"#,
    );
    assert_eq!(r.code, 200, "{}", r.body);
    for part in [
        r#""model":null"#,
        r#""effort":"low""#,
        r#""permission":"read-only""#,
        r#""title":"Parser <1>""#,
    ] {
        assert!(r.body.contains(part), "{part}: {}", r.body);
    }
    // The list and a new request say the same.
    let pid = session(&f, &sid).project_id;
    let list = f.get(&format!("/api/projects/{pid}/sessions"), &[]);
    assert_eq!(list.body, format!("[{}]", r.body));

    for (body, want) in [
        (
            "{}",
            "Send at least one of model, effort, permission, title and archived",
        ),
        (r#"{"status":"idle"}"#, "Unexpected request fields"),
        (r#"{"player":"codex"}"#, "Unexpected request fields"),
        (
            r#"{"model":"x","worktree":null}"#,
            "Unexpected request fields",
        ),
        (r#"{"model":7}"#, "model must be a non-empty string or null"),
        (
            r#"{"model":"--resume"}"#,
            "model must be a non-empty string or null",
        ),
        (r#"{"permission":"root"}"#, "Unknown permission mode"),
        (
            r#"{"title":"a\nb"}"#,
            "title must contain 1 to 200 characters and no control characters",
        ),
        ("[]", "Unexpected request fields"),
        ("nonsense", "Invalid JSON body"),
    ] {
        let r = patch(&f, &sid, body);
        assert_eq!(
            (r.code, text_field(&r, "error").as_str()),
            (400, want),
            "{body}"
        );
    }
    let r = patch(&f, &sid, r#"{"effort":"ultra"}"#);
    assert!(
        r.code == 400 && r.body.contains("effort must be null"),
        "{}",
        r.body
    );
    assert_eq!(patch(&f, "missing", r#"{"title":"x"}"#).code, 404);

    // Only with the token and from the page itself, as everything else.
    let target = format!("/api/sessions/{sid}");
    let body = Some(r#"{"permission":"full"}"#);
    let r = f.call("PATCH", &target, body, &[("Authorization", "")]);
    assert_eq!(r.code, 401);
    let r = f.call("PATCH", &target, body, &[("Origin", "https://evil.test")]);
    assert_eq!(r.code, 403);
    assert_eq!(session(&f, &sid).permission, "read-only");
    let r = f.get(&target, &[]);
    assert_eq!((r.code, r.header("Allow")), (405, "PATCH, DELETE"));
}

#[test]
fn a_running_turn_refuses_all_but_a_title() {
    let player = ControlledPlayer::new();
    let (f, folder, _) = fixture("change-while-running", Arc::clone(&player));
    let sid = new_session(&f, &folder, "{}");
    let messages = format!("/api/sessions/{sid}/messages");
    assert_eq!(post(&f, &messages, r#"{"prompt":"go"}"#).code, 202);
    player.started.wait();
    let r = patch(&f, &sid, r#"{"permission":"full"}"#);
    assert_eq!(r.code, 409, "{}", r.body);
    assert_eq!(patch(&f, &sid, r#"{"title":"Now"}"#).code, 200);
    player.proceed.set();
    f.app.inner.manager.wait(&sid);
    assert_eq!(patch(&f, &sid, r#"{"permission":"full"}"#).code, 200);
}

#[test]
fn api_archive_delete_and_remove() {
    let (f, folder, _) = fixture("remove-routes", ControlledPlayer::new());
    let sid = new_session(&f, &folder, r#"{"player":"codex"}"#);
    let pid = session(&f, &sid).project_id;
    let r = patch(&f, &sid, r#"{"archived":true}"#);
    assert!(
        r.code == 200 && r.body.contains(r#""archived":true"#),
        "{}",
        r.body
    );
    let list = f.get(&format!("/api/projects/{pid}/sessions"), &[]);
    assert!(list.body.contains(&sid), "{}", list.body);
    let r = patch(&f, &sid, r#"{"archived":1}"#);
    assert_eq!(
        (r.code, text_field(&r, "error").as_str()),
        (400, "archived must be true or false")
    );

    let delete = |path: &str| f.call("DELETE", path, None, &[]);
    let path = format!("/api/sessions/{sid}");
    assert_eq!(
        f.call("DELETE", &path, None, &[("Authorization", "")]).code,
        401
    );
    let r = delete(&path);
    assert_eq!((r.code, r.body.as_str()), (200, "{}"));
    assert_eq!(delete(&path).code, 404);
    assert_eq!(delete("/api/sessions/%FF").code, 404);

    let path = format!("/api/projects/{pid}");
    let r = f.get(&path, &[]);
    assert_eq!((r.code, r.header("Allow")), (405, "DELETE"));
    let r = delete(&path);
    assert_eq!((r.code, r.body.as_str()), (200, "{}"));
    assert_eq!(f.get("/api/projects", &[]).body, "[]");
    assert_eq!(delete("/api/projects/nope").code, 404);
}
