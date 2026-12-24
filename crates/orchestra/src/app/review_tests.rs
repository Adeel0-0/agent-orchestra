//! The review route. Each test names the Go test in `internal/app` it matches.

use std::path::PathBuf;

use super::super::tests::{Fixture, Reply};
use super::*;
use crate::app::gitread::tests::have_git;
use crate::app::worktree::tests::{git, git_project, write_file};

fn json(r: &Reply) -> Map {
    gojson::decode(r.body.as_bytes())
        .ok()
        .and_then(Value::into_object)
        .unwrap_or_else(|| panic!("not an object ({}): {}", r.code, r.body))
}

fn text(m: &Map, key: &str) -> String {
    match m.get(key) {
        Some(Value::String(s)) => s.clone(),
        other => panic!("{key} = {other:?}"),
    }
}

fn post(f: &Fixture, target: &str, body: &str) -> Reply {
    f.call("POST", target, Some(body), &[])
}

#[track_caller]
fn answers(r: &Reply, code: u16, body: &str) {
    assert_eq!((r.code, r.body.as_str()), (code, body));
}

/// An app with an isolated session: its review route, worktree and project.
struct Isolated {
    f: Fixture,
    sid: String,
    target: String,
    worktree: PathBuf,
    project: PathBuf,
}

fn isolated(name: &str) -> Option<Isolated> {
    if !have_git(name) {
        return None;
    }
    let f = Fixture::new(name, |_| {});
    let project = git_project(f.dir.path());
    let mut quoted = String::new();
    gojson::encode_string_compact(&project.to_string_lossy(), false, &mut quoted);
    let added = post(&f, "/api/projects", &format!(r#"{{"path":{quoted}}}"#));
    let sessions = format!("/api/projects/{}/sessions", text(&json(&added), "id"));
    let r = post(&f, &sessions, r#"{"isolated":true}"#);
    assert_eq!(r.code, 201, "{}", r.body);
    let session = json(&r);
    let sid = text(&session, "id");
    Some(Isolated {
        target: format!("/api/sessions/{sid}/review"),
        worktree: PathBuf::from(text(&session, "worktree")),
        f,
        sid,
        project,
    })
}

/// Go: `TestAPIIsolatedSessionReviewRoutes` (creating the session is also in
/// `data_tests.rs`).
#[test]
fn api_isolated_session_review_routes() {
    let Some(t) = isolated("review-routes") else {
        return;
    };
    let (f, target) = (&t.f, &t.target);
    write_file(&t.worktree.join("greeting.txt"), "changed\n");
    let branch = git(&t.worktree, &["rev-parse", "--abbrev-ref", "HEAD"]);
    let gh = orchestra_platform::find::resolve("gh").is_some();
    // Go's map: sorted keys, whole numbers.
    let state = format!(
        r#"{{"ahead":0,"branch":"{branch}","dirty":1,"gh_available":{gh},"has_remote":false,"isolated":true,"problem":null,"status":"idle","target_branch":"main","verify_command":null}}"#
    );
    answers(&f.get(target, &[]), 200, &state);
    let unknown = r#"{"error":"action must be commit, discard, merge, pr or verify"}"#;
    for body in [r#"{"action":"explode"}"#, r#"{"action":1}"#, "{}"] {
        answers(&post(f, target, body), 400, unknown);
    }
    assert_eq!(post(f, target, r#"{"action":"merge","x":1}"#).code, 400);
    answers(
        &post(f, target, r#"{"action":"merge"}"#),
        409,
        r#"{"error":"Commit or discard the session's uncommitted changes before merging"}"#,
    );
    let r = post(f, target, r#"{"action":"commit","message":"change <a>"}"#);
    let commit = git(&t.worktree, &["rev-parse", "--short", "HEAD"]);
    answers(&r, 200, &format!(r#"{{"commit":"{commit}","ok":true}}"#));
    let r = post(f, target, r#"{"action":"merge"}"#);
    let commit = git(&t.project, &["rev-parse", "--short", "HEAD"]);
    answers(
        &r,
        200,
        &format!(r#"{{"commit":"{commit}","ok":true,"target_branch":"main"}}"#),
    );
    let merged = std::fs::read_to_string(t.project.join("greeting.txt")).unwrap();
    assert_eq!(merged, "changed\n");
    let messages = format!("/api/sessions/{}/messages", t.sid);
    assert_eq!(post(f, &messages, r#"{"prompt":"more"}"#).code, 409);
    answers(
        &post(f, target, r#"{"action":"verify"}"#),
        409,
        r#"{"error":"This session was already merged"}"#,
    );
    let r = f.get(&format!("/api/sessions/{}/diff", t.sid), &[]);
    assert_eq!((r.code, text(&json(&r), "diff").as_str()), (200, ""));
}

/// Go's `review`: discard answers only `ok`, and needs `true` itself.
#[test]
fn discard_needs_a_real_true() {
    let Some(t) = isolated("review-discard") else {
        return;
    };
    for body in [
        r#"{"action":"discard"}"#,
        r#"{"action":"discard","confirm":"true"}"#,
        r#"{"action":"discard","confirm":1}"#,
    ] {
        answers(
            &post(&t.f, &t.target, body),
            400,
            r#"{"error":"Discarding deletes the session's work; repeat with confirm=true"}"#,
        );
    }
    assert!(t.worktree.exists());
    let r = post(&t.f, &t.target, r#"{"action":"discard","confirm":true}"#);
    answers(&r, 200, r#"{"ok":true}"#);
    assert!(!t.worktree.exists());
}

/// Go's `review` and `App.Close`: Verify answers 202 at once, and closing the app waits
/// for its result, so the folder isn't left blocked.
#[test]
fn verify_answers_at_once_and_close_waits_for_it() {
    let Some(t) = isolated("review-verify") else {
        return;
    };
    let (f, target) = (&t.f, &t.target);
    answers(
        &post(f, target, r#"{"action":"verify"}"#),
        400,
        r#"{"error":"Set pipeline.verify_command in the project's orchestra.json to use Verify"}"#,
    );
    write_file(
        &t.project.join("orchestra.json"),
        r#"{"pipeline": {"verify_command": "git status"}}"#,
    );
    let r = post(f, target, r#"{"action":"verify"}"#);
    answers(&r, 202, r#"{"status":"verifying"}"#);
    f.app.close().unwrap();
    let store = crate::store::tests::open_store(&f.dir.path().join("data"));
    assert!(!store.blocked(&t.sid).unwrap(), "left blocked by close");
    let events = store.events(&t.sid, 0, 100).unwrap();
    let kinds: Vec<&str> = events.iter().map(|r| r.kind.as_str()).collect();
    assert_eq!(kinds, ["verify.started", "verify.result"]);
    store.close().unwrap();
}

/// An unknown session is Go's 404 for the state and every action.
#[test]
fn an_unknown_session_is_not_found() {
    let f = Fixture::new("review-unknown", |_| {});
    let target = "/api/sessions/nope/review";
    let want = f.get(target, &[]);
    assert_eq!(want.code, 404, "{}", want.body);
    for body in [
        r#"{"action":"commit","message":"m"}"#,
        r#"{"action":"discard","confirm":true}"#,
        r#"{"action":"merge"}"#,
        r#"{"action":"pr"}"#,
        r#"{"action":"verify"}"#,
    ] {
        answers(&post(&f, target, body), 404, &want.body);
    }
}

/// Go: `TestAPIAnswersARefusedPushWithWhatToConfirm`.
#[test]
fn api_answers_a_refused_push_with_what_to_confirm() {
    let Some(t) = isolated("review-confirm") else {
        return;
    };
    let (f, target) = (&t.f, &t.target);
    write_file(&t.worktree.join("greeting.txt"), "changed\n");
    let r = post(f, target, r#"{"action":"commit","message":"m"}"#);
    assert_eq!(r.code, 200, "{}", r.body);
    let other = t.f.dir.path().join("other.git");
    let other = other.to_string_lossy();
    git(f.dir.path(), &["init", "-q", "--bare", &other]);
    git(&t.worktree, &["remote", "add", "origin", &other]);

    let r = post(f, target, r#"{"action":"pr"}"#);
    let asked = json(&r);
    assert_eq!((r.code, asked.len()), (409, 2), "{}", r.body);
    assert_eq!(text(&asked, "confirm"), other);
    assert!(text(&asked, "error").contains(&*other), "{}", r.body);
    assert!(r.body.starts_with(r#"{"confirm":""#), "{}", r.body);
    // The answer also survives the trip when part of the address is hidden.
    let hidden = "https://example.invalid/mine.git?token=secret";
    git(&t.worktree, &["remote", "set-url", "origin", hidden]);
    let mut confirm = String::new();
    let asked = json(&post(f, target, r#"{"action":"pr"}"#));
    gojson::encode_string_compact(&text(&asked, "confirm"), false, &mut confirm);
    let r = post(
        f,
        target,
        &format!(r#"{{"action":"pr","confirm":{confirm}}}"#),
    );
    assert_eq!((r.code, json(&r).len()), (409, 1), "{}", r.body);
    assert!(r.body.contains("Push failed"), "{}", r.body);
    assert!(!r.body.contains("secret"), "{}", r.body);
    // Any other conflict has nothing to confirm.
    let r = post(f, target, r#"{"action":"commit","message":"m"}"#);
    assert_eq!((r.code, json(&r).len()), (409, 1), "{}", r.body);
}
