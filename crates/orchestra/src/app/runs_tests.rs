//! The run routes. Each test names the Go test in `internal/app` it matches.

use std::time::{Duration, Instant};

use super::super::tests::{Fixture, Reply};
use super::*;
use crate::app::gitread::tests::have_git;
use crate::app::worktree::tests::git_project;
use crate::gojson;
use crate::players::{CleanupError, Context, Emit, PermissionError, Player, SendError};

/// Works until its turn is cancelled.
struct Blocker;

impl Player for Blocker {
    fn id(&self) -> &str {
        "codex"
    }
    fn session_id(&self) -> String {
        String::new()
    }
    fn send(&self, ctx: &Context, _prompt: &str, _emit: Emit<'_>) -> Result<(), SendError> {
        ctx.wait();
        Err(SendError::Cancelled)
    }
    fn answer_permission(&self, _rid: &str, _allow: bool) -> Result<(), PermissionError> {
        Ok(())
    }
    fn cleanup(&self) -> Result<(), CleanupError> {
        Ok(())
    }
}

fn field(r: &Reply, key: &str) -> String {
    let map = gojson::decode(r.body.as_bytes())
        .ok()
        .and_then(Value::into_object)
        .unwrap_or_else(|| panic!("not an object ({}): {}", r.code, r.body));
    match map.get(key) {
        Some(Value::String(s)) => s.clone(),
        other => panic!("{key} = {other:?}"),
    }
}

#[track_caller]
fn answers(r: &Reply, code: u16, body: &str) {
    assert_eq!((r.code, r.body.as_str()), (code, body));
}

/// Go: `TestAPIRunRoutes`.
#[test]
fn api_run_routes() {
    let name = "run-routes";
    if !have_git(name) {
        return;
    }
    let f = Fixture::new(name, |c| {
        c.factory = Some(Arc::new(|_, _| {
            let p: Box<dyn Player> = Box::new(Blocker);
            Ok(p)
        }));
    });
    let post = |target: &str, body: &str| f.call("POST", target, Some(body), &[]);
    let project = git_project(f.dir.path());
    let mut quoted = String::new();
    gojson::encode_string_compact(&project.to_string_lossy(), false, &mut quoted);
    let pid = field(
        &post("/api/projects", &format!(r#"{{"path":{quoted}}}"#)),
        "id",
    );
    let runs = format!("/api/projects/{pid}/runs");
    answers(&f.get(&runs, &[]), 200, "[]");
    answers(
        &post(&runs, r#"{"kind":"race","prompt":"x"}"#),
        400,
        r#"{"error":"A race needs 2 to 4 entrants"}"#,
    );
    assert_eq!(
        post(&runs, r#"{"kind":"race","prompt":"x","extra":1}"#).code,
        400
    );
    let r = post(
        &runs,
        r#"{"kind":"race","prompt":"x <y>","entrants":[{"player":"codex"},{"player":"codex","model":"m"}]}"#,
    );
    assert_eq!(r.code, 201, "{}", r.body);
    assert_eq!(field(&r, "status"), "running");
    assert!(r.body.contains(r#""prompt":"x <y>""#), "{}", r.body);
    let id = field(&r, "id");
    let run = format!("/api/runs/{id}");
    let got = f.get(&run, &[]);
    assert_eq!((got.code, field(&got, "kind").as_str()), (200, "race"));
    let list = f.get(&runs, &[]);
    assert_eq!(list.code, 200);
    assert!(
        list.body.starts_with('[') && list.body.contains(&id),
        "{}",
        list.body
    );
    answers(
        &post(&format!("{run}/keep"), r#"{"session_id":"x"}"#),
        409,
        r#"{"error":"Only a finished race can keep an entry"}"#,
    );
    let named = r#"{"error":"session_id must name a race entry"}"#;
    answers(&post(&format!("{run}/keep"), "{}"), 400, named);
    // The body of a cancel isn't read, so it can be anything.
    answers(
        &post(&format!("{run}/cancel"), "not JSON"),
        200,
        r#"{"ok":true}"#,
    );
    let until = Instant::now() + Duration::from_secs(20);
    while field(&f.get(&run, &[]), "status") != "cancelled" {
        assert!(Instant::now() < until, "the run was not cancelled");
        std::thread::sleep(Duration::from_millis(10));
    }
    answers(
        &f.get("/api/runs/missing", &[]),
        404,
        r#"{"error":"Unknown run"}"#,
    );
    let r = f.call("POST", "/api/runs/missing/cancel", None, &[]);
    answers(&r, 404, r#"{"error":"Unknown run"}"#);
    answers(
        &f.get("/api/projects/missing/runs", &[]),
        404,
        r#"{"error":"Unknown project"}"#,
    );
    assert_eq!(f.call("DELETE", &runs, None, &[]).code, 405);
}
