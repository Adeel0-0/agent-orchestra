//! The data endpoints. Each test names the Go test in `internal/app` it matches; the
//! others check Go behaviour measured with Go 1.27.2 or the comparison suite
//! (`tests/parity/app_data_test.go`).

use std::sync::Arc;

use super::super::tests::{Fixture, Reply};
use super::*;
use crate::gojson::{Value, decode};

fn json(r: &Reply) -> Value {
    decode(r.body.as_bytes()).unwrap_or_else(|_| panic!("not JSON ({}): {}", r.code, r.body))
}

fn field(v: &Value, key: &str) -> Value {
    match v {
        Value::Object(m) => m.get(key).cloned().unwrap_or(Value::Null),
        _ => panic!("not an object: {v:?}"),
    }
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        _ => panic!("not a string: {v:?}"),
    }
}

fn length(v: &Value) -> usize {
    match v {
        Value::Array(a) => a.len(),
        _ => panic!("not a list: {v:?}"),
    }
}

/// A fixture with a project folder; returns it and the folder as JSON text.
fn with_project(name: &str) -> (Fixture, String) {
    let f = Fixture::new(name, |_| {});
    let folder = f.dir.path().join("project");
    std::fs::create_dir_all(&folder).unwrap();
    let mut quoted = String::new();
    gojson::encode_string_compact(&folder.to_string_lossy(), false, &mut quoted);
    (f, quoted)
}

fn post(f: &Fixture, target: &str, body: &str) -> Reply {
    f.call("POST", target, Some(body), &[])
}

fn add_project(f: &Fixture, quoted: &str) -> String {
    let r = post(f, "/api/projects", &format!(r#"{{"path":{quoted}}}"#));
    assert_eq!(r.code, 201, "{}", r.body);
    text(&field(&json(&r), "id"))
}

/// Go: `TestAPIProjectSessionSettingsAndDiffEndpoints` (projects and sessions; the
/// diff is PR 3D).
#[test]
fn api_project_session_settings_endpoints() {
    let (f, folder) = with_project("data-api");
    let pid = add_project(&f, &folder);
    assert_eq!(length(&json(&f.get("/api/projects", &[]))), 1);
    let r = post(
        &f,
        &format!("/api/projects/{pid}/sessions"),
        r#"{"player":"codex","title":"test"}"#,
    );
    assert_eq!(r.code, 201, "{}", r.body);
    let session = json(&r);
    let keys = [
        "id",
        "project_id",
        "player",
        "model",
        "title",
        "worktree",
        "backend_session_id",
        "status",
        "created",
        "updated",
        "permission",
        "base_commit",
    ];
    for key in keys {
        assert!(
            r.body.contains(&format!("\"{key}\":")),
            "lacks {key}: {}",
            r.body
        );
    }
    assert_eq!(text(&field(&session, "title")), "test");
    assert_eq!(text(&field(&session, "permission")), "edit");
    let r = f.get(&format!("/api/projects/{pid}/sessions"), &[]);
    assert_eq!((r.code, length(&json(&r))), (200, 1));
}

/// Go: `TestAPIPlayersCombinesHealthAndCatalog`.
#[test]
fn api_players_combines_health_and_catalog() {
    let f = Fixture::new("data-players", |c| {
        c.player_health = Some(Arc::new(|| {
            vec![
                PlayerHealth {
                    id: "codex".to_owned(),
                    name: "Codex".to_owned(),
                    path: Some("C:/bin/codex".to_owned()),
                    version: Some("codex 1.0".to_owned()),
                    ..PlayerHealth::default()
                },
                PlayerHealth {
                    id: "openrouter".to_owned(),
                    name: "OpenRouter".to_owned(),
                    logged_in: Some(false),
                    ..PlayerHealth::default()
                },
            ]
        }));
        c.models = Some(Arc::new(|| Err("catalog offline".into())));
        c.key_present = Some(Arc::new(|| true));
    });
    let r = f.get("/api/players", &[]);
    let want = concat!(
        r#"[{"id":"codex","name":"Codex","path":"C:/bin/codex","version":"codex 1.0","logged_in":null,"fix":null,"ready":true,"models":[],"models_error":null},"#,
        r#"{"id":"openrouter","name":"OpenRouter","path":null,"version":null,"logged_in":false,"fix":null,"ready":false,"models":[],"models_error":"catalog offline"}]"#
    );
    assert_eq!((r.code, r.body.as_str()), (200, want));
    assert!(
        f.get("/api/settings", &[])
            .body
            .ends_with(r#""openrouter_key_present":true}"#)
    );
}

/// The catalog goes only to `openrouter`, members escaped as Go's `json.Marshal`
/// escapes them inside `orderedObject`; no callbacks list nothing.
#[test]
fn players_catalog_is_escaped_like_go() {
    let f = Fixture::new("data-catalog", |c| {
        c.player_health = Some(Arc::new(|| {
            vec![PlayerHealth {
                id: "openrouter".to_owned(),
                name: "<b>".to_owned(),
                ..PlayerHealth::default()
            }]
        }));
        c.models = Some(Arc::new(|| Ok(Some(vec![Value::String("a&b".to_owned())]))));
    });
    assert_eq!(
        f.get("/api/players", &[]).body,
        r#"[{"id":"openrouter","name":"\u003cb\u003e","path":null,"version":null,"logged_in":null,"fix":null,"ready":false,"models":["a\u0026b"],"models_error":null}]"#
    );
    let none = Fixture::new("data-no-players", |_| {});
    assert_eq!(none.get("/api/players", &[]).body, "[]");
}

/// Go: `TestAPIValidationErrorsAreCleanAndSecretsAreNotSettings` (the projects part).
#[test]
fn api_validation_errors_are_clean() {
    let (f, folder) = with_project("data-validation");
    let bodies = [
        r#"{"path":"../missing"}"#.to_owned(),
        format!(r#"{{"path":{folder},"extra":1}}"#),
        "[1]".to_owned(),
        "not-json".to_owned(),
        "{\"path\": \"\u{fffd}\"}".to_owned(),
    ];
    for body in &bodies {
        let r = post(&f, "/api/projects", body);
        assert_eq!(r.code, 400, "{body} -> {}", r.body);
        assert!(matches!(field(&json(&r), "error"), Value::String(_)));
    }
    let r = f.get("/api/projects/missing/sessions", &[]);
    assert_eq!(
        (r.code, r.body.as_str()),
        (404, r#"{"error":"Unknown project"}"#)
    );
    let r = f.get("/api/projects/%FF/sessions", &[]);
    assert_eq!(
        (r.code, r.body.as_str()),
        (404, r#"{"error":"Unknown project"}"#)
    );
}

/// Go's `sessions` handler, in its order: the body, then the project, then git, then
/// `isolated`, then the store's checks.
#[test]
fn session_creation_errors_follow_go() {
    let (f, folder) = with_project("data-session-errors");
    let pid = add_project(&f, &folder);
    let target = format!("/api/projects/{pid}/sessions");
    let cases = [
        (
            "/api/projects/missing/sessions",
            r#"{}"#,
            404,
            "Unknown project",
        ),
        (
            target.as_str(),
            r#"{"isolated":"yes"}"#,
            400,
            "isolated must be true or false",
        ),
        (
            target.as_str(),
            r#"{"isolated":null}"#,
            400,
            "isolated must be true or false",
        ),
        (
            target.as_str(),
            r#"{"isolated":true}"#,
            400,
            "Isolated sessions need a git project with at least one commit",
        ),
        (
            target.as_str(),
            r#"{"player":"nobody"}"#,
            400,
            "Unknown player",
        ),
        (target.as_str(), r#"{"player":null}"#, 400, "Unknown player"),
        (
            target.as_str(),
            r#"{"permission":"root"}"#,
            400,
            "Unknown permission mode",
        ),
        (
            target.as_str(),
            r#"{"model":""}"#,
            400,
            "model must be a non-empty string or null",
        ),
        (
            target.as_str(),
            r#"{"player":"openrouter"}"#,
            400,
            "OpenRouter requires a model",
        ),
        (
            target.as_str(),
            r#"{"title":""}"#,
            400,
            "title must contain 1 to 200 characters",
        ),
        (
            target.as_str(),
            r#"{"other":1}"#,
            400,
            "Unexpected request fields",
        ),
    ];
    for (target, body, code, msg) in cases {
        let r = post(&f, target, body);
        assert_eq!(r.code, code, "{body} -> {}", r.body);
        assert_eq!(text(&field(&json(&r), "error")), msg, "{body}");
    }
    // A null title is the default title.
    let r = post(&f, &target, r#"{"title":null}"#);
    assert_eq!(
        (r.code, text(&field(&json(&r), "title"))),
        (201, "New session".to_owned())
    );
    assert_eq!(field(&json(&r), "base_commit"), Value::Null);
}

/// A project with a commit gives sessions its `HEAD` as `base_commit`; an isolated
/// session there needs PR 3D's worktree and answers 501.
#[test]
fn a_git_project_gives_the_base_commit() {
    if !crate::app::gitread::tests::have_git("a_git_project_gives_the_base_commit") {
        return;
    }
    let (f, folder) = with_project("data-git");
    let dir = f.dir.path().join("project");
    // The test's git ignores the user's and the system's settings.
    let empty_config = f.dir.path().join("gitconfig");
    std::fs::write(&empty_config, "").unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .env("GIT_CONFIG_GLOBAL", &empty_config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .arg("-C")
            .arg(&dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "-q", "--allow-empty", "-m", "first"]);
    let head = git(&["rev-parse", "HEAD"]);
    let pid = add_project(&f, &folder);
    let target = format!("/api/projects/{pid}/sessions");
    let r = post(&f, &target, "{}");
    assert_eq!(r.code, 201, "{}", r.body);
    assert_eq!(text(&field(&json(&r), "base_commit")), head);
    let r = post(&f, &target, r#"{"isolated":true}"#);
    assert_eq!((r.code, r.body.as_str()), (501, NOT_PORTED));
}

/// The search route: `q` from the query string, checked before the project.
#[test]
fn search_route_answers_like_go() {
    let (f, folder) = with_project("data-search");
    let pid = add_project(&f, &folder);
    post(
        &f,
        &format!("/api/projects/{pid}/sessions"),
        r#"{"title":"Fix <the> parser"}"#,
    );
    let r = f.get(&format!("/api/projects/{pid}/search?q=PARSER"), &[]);
    assert_eq!(r.code, 200);
    assert!(
        r.body.starts_with(r#"{"hits":[{"session_id":""#),
        "{}",
        r.body
    );
    assert!(r.body.ends_with(r#","title":"Fix <the> parser","where":"title","snippet":"Fix <the> parser"}],"partial":false}"#), "{}", r.body);
    // Go's `url.ParseQuery` skips a pair with a bad escape and keeps the next `q`.
    for query in ["q=nothing+here", "q=%ZZ&q=ok"] {
        let r = f.get(&format!("/api/projects/{pid}/search?{query}"), &[]);
        assert_eq!(r.body, r#"{"hits":[],"partial":false}"#, "{query}");
    }
    for target in [
        format!("/api/projects/{pid}/search"),
        format!("/api/projects/{pid}/search?q=x"),
        "/api/projects/missing/search?q=x".to_owned(),
        "/api/projects/%FF/search".to_owned(),
    ] {
        let r = f.get(&target, &[]);
        assert_eq!(
            (r.code, r.body.as_str()),
            (
                400,
                r#"{"error":"Search text must be 2 to 200 characters"}"#
            ),
            "{target}"
        );
    }
    for target in [
        "/api/projects/missing/search?q=xy",
        "/api/projects/%FF/search?q=xy",
    ] {
        let r = f.get(target, &[]);
        assert_eq!(
            (r.code, r.body.as_str()),
            (404, r#"{"error":"Unknown project"}"#)
        );
    }
}

/// Review M1: a search reads each session under the store lock but matches outside
/// it, as Go's `SearchSessions` takes the database only for each `s.query`. A long
/// match must not hold up other API calls, and stops at the 3 s deadline.
#[test]
fn a_long_search_does_not_block_other_calls() {
    let (f, folder) = with_project("data-search-slow");
    let pid = add_project(&f, &folder);
    let r = post(&f, &format!("/api/projects/{pid}/sessions"), "{}");
    let sid = text(&field(&json(&r), "id"));
    let ev: std::collections::BTreeMap<String, Value> = [
        ("type".to_owned(), Value::String("text.delta".to_owned())),
        ("text".to_owned(), Value::String("a".repeat(8 << 20))),
    ]
    .into();
    f.rt.block_on(
        f.app
            .with_store(move |s| s.append(&sid, &ev, None).map(|_| ())),
    )
    .unwrap();
    let f = Arc::new(f);
    let q = format!("{}b", "a".repeat(199));
    let target = format!("/api/projects/{pid}/search?q={q}");
    // Told when the search has read the event (under the store lock) and starts
    // matching it (without the lock); no fixed sleep, so a slow machine can't fail it.
    let matching = crate::store::matching_started::watch(&q);
    let started = std::time::Instant::now();
    let searching = {
        let f = Arc::clone(&f);
        std::thread::spawn(move || (f.get(&target, &[]), started.elapsed()))
    };
    matching
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("the search never started matching");
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let f = Arc::clone(&f);
        std::thread::spawn(move || {
            let r = f.get("/api/projects", &[]);
            let _ = tx.send(r.code);
        });
    }
    // The match itself runs until the 3 s deadline (in a debug build); the other call
    // must answer while it does.
    let code = rx.recv_timeout(std::time::Duration::from_millis(1000));
    assert_eq!(code, Ok(200), "GET /api/projects waited for the search");
    let (r, took) = searching.join().unwrap();
    assert_eq!(r.code, 200, "{}", r.body);
    // Partial only if the match outlasted the 3 s deadline, which depends on the
    // machine; the store test checks the deadline itself.
    assert!(
        r.body == r#"{"hits":[],"partial":true}"# || r.body == r#"{"hits":[],"partial":false}"#,
        "{}",
        r.body
    );
    assert!(took < std::time::Duration::from_secs(6), "took {took:?}");
}

/// Review M2: Go resolves a new project's folder before it takes the database, so a
/// folder that is slow to resolve (an unreachable share, a hung mount) doesn't hold
/// up other API calls.
#[test]
fn a_slow_project_folder_does_not_block_other_calls() {
    let (f, quoted) = with_project("data-slow-resolve");
    let raw = f.dir.path().join("project").to_string_lossy().into_owned();
    crate::store::slow_resolve::add(&raw, std::time::Duration::from_secs(3));
    let f = Arc::new(f);
    let adding = {
        let f = Arc::clone(&f);
        std::thread::spawn(move || post(&f, "/api/projects", &format!(r#"{{"path":{quoted}}}"#)))
    };
    std::thread::sleep(std::time::Duration::from_millis(300));
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let f = Arc::clone(&f);
        std::thread::spawn(move || {
            let _ = tx.send(f.get("/api/projects", &[]).code);
        });
    }
    let code = rx.recv_timeout(std::time::Duration::from_millis(1500));
    assert_eq!(code, Ok(200), "GET /api/projects waited for the folder");
    let r = adding.join().unwrap();
    assert_eq!(r.code, 201, "{}", r.body);
}

/// Review L1: an attachment is read whole into memory, so a file larger than the
/// upload limit (planted by someone else) is not read: it is answered as Go answers
/// a file it can't read. Go streams it; see `docs/rust/PORTING.md`.
#[test]
fn an_oversized_attachment_is_not_read() {
    let (f, folder) = with_project("data-attach-big");
    let pid = add_project(&f, &folder);
    let r = post(&f, &format!("/api/projects/{pid}/sessions"), "{}");
    let sid = text(&field(&json(&r), "id"));
    let dir = f.dir.path().join("data").join("attachments").join(&sid);
    std::fs::create_dir_all(&dir).unwrap();
    let limit = 5 << 20;
    let mut big = b"GIF89a".to_vec();
    big.resize(limit, b'x');
    std::fs::write(dir.join("000000000000000a.gif"), &big).unwrap();
    big.push(b'x');
    std::fs::write(dir.join("000000000000000b.gif"), &big).unwrap();
    let r = f.get(
        &format!("/api/sessions/{sid}/attachments/000000000000000a.gif"),
        &[],
    );
    assert_eq!((r.code, r.body.len()), (200, limit));
    let r = f.get(
        &format!("/api/sessions/{sid}/attachments/000000000000000b.gif"),
        &[],
    );
    assert_eq!(
        (r.code, r.body.len()),
        (500, 26),
        "an oversized file was served"
    );
    assert_eq!(r.body, "500 Internal Server Error\n");
}

/// The attachment route: Go's `AttachmentPath`, then `http.ServeFile`.
#[test]
fn attachments_are_served_by_name_only() {
    let (f, folder) = with_project("data-attach");
    let pid = add_project(&f, &folder);
    let r = post(&f, &format!("/api/projects/{pid}/sessions"), "{}");
    let sid = text(&field(&json(&r), "id"));
    let dir = f.dir.path().join("data").join("attachments").join(&sid);
    std::fs::create_dir_all(&dir).unwrap();
    let name = "0123456789abcdef.gif";
    std::fs::write(dir.join(name), b"GIF89a-data").unwrap();
    std::fs::write(f.dir.path().join("secret.gif"), b"GIF89a-secret").unwrap();
    let target = format!("/api/sessions/{sid}/attachments/{name}");
    let r = f.get(&target, &[]);
    assert_eq!((r.code, r.body.as_str()), (200, "GIF89a-data"));
    assert_eq!(r.header("Content-Type"), "image/gif");
    assert_eq!(r.header("Content-Disposition"), "inline");
    assert_eq!(r.header("Accept-Ranges"), "bytes");
    let modified = r.header("Last-Modified").to_owned();
    assert!(modified.ends_with(" GMT"), "{modified}");
    let r = f.get(&target, &[("If-Modified-Since", &modified)]);
    assert_eq!((r.code, r.header("Content-Type")), (304, ""));
    let r = f.get(&target, &[("Range", "bytes=0-2")]);
    assert_eq!((r.code, r.body.as_str()), (206, "GIF"));
    // A decoded `/` makes more path segments: no route.
    for target in [
        format!("/api/sessions/{sid}/attachments/..%2Fsecret.gif"),
        format!("/api/sessions/{sid}/attachments/%2F..%2F..%2Fsecret.gif"),
        format!("/api/sessions/{sid}/attachments/../../secret.gif"),
    ] {
        let r = f.get(&target, &[]);
        assert_eq!(
            (r.code, r.body.as_str()),
            (404, "404 page not found\n"),
            "{target}"
        );
    }
    let unknown = [
        format!("/api/sessions/{sid}/attachments/..%5Csecret.gif"),
        format!("/api/sessions/{sid}/attachments/..%5C..%5C..%5Csecret.gif"),
        format!("/api/sessions/{sid}/attachments/C:%5Csecret.gif"),
        format!("/api/sessions/{sid}/attachments/%5C%5Cserver%5Cshare%5Ca.gif"),
        format!("/api/sessions/{sid}/attachments/.."),
        format!("/api/sessions/{sid}/attachments/0123456789abcdef.gif%00"),
        format!("/api/sessions/{sid}/attachments/0123456789ABCDEF.gif"),
        format!("/api/sessions/{sid}/attachments/0123456789abcdef.png"),
    ];
    for target in &unknown {
        let r = f.get(target, &[]);
        assert_eq!(
            (r.code, r.body.as_str()),
            (404, r#"{"error":"Unknown attachment"}"#),
            "{target}"
        );
    }
    for target in [
        format!("/api/sessions/missing/attachments/{name}"),
        format!("/api/sessions/%FF/attachments/{name}"),
    ] {
        let r = f.get(&target, &[]);
        assert_eq!(
            (r.code, r.body.as_str()),
            (404, r#"{"error":"Unknown session"}"#)
        );
    }
    assert_eq!(f.call("POST", &target, None, &[]).code, 405);
}

#[test]
fn dot_dot_elements_are_found_like_go() {
    assert!(contains_dot_dot(b"/a/../b"));
    assert!(contains_dot_dot(b"/a\\..\\b"));
    assert!(contains_dot_dot(b".."));
    assert!(!contains_dot_dot(b"/a/..b/c"));
    assert!(!contains_dot_dot(b"/a/.../c"));
}
