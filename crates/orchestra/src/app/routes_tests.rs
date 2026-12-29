//! Routing, from Go's `App.route`, `sessionRoute` and `methodAllowed`
//! (`internal/app/server.go`). Go has no unit test of its own for these; the
//! parity scenarios in `tests/parity/app_test.go` compare every route over HTTP.

use super::*;

#[test]
fn routes_match_go() {
    let cases: &[(&str, bool, bool, Route<'_>)] = &[
        ("/api/capabilities", false, false, Route::Capabilities),
        ("/api/projects", false, false, Route::Projects),
        (
            "/api/projects/p1/sessions",
            false,
            false,
            Route::ProjectSessions(b"p1"),
        ),
        ("/api/projects//sessions", false, false, Route::NotFound),
        ("/api/projects/p1/other", false, false, Route::NotFound),
        ("/api/runs/r1", false, false, Route::Run(b"r1")),
        (
            "/api/runs/r1/keep",
            false,
            false,
            Route::RunAction(b"r1", b"keep"),
        ),
        ("/api/runs/r1/stop", false, false, Route::NotFound),
        (
            "/api/sessions/s1/messages",
            false,
            false,
            Route::SessionMessages(b"s1"),
        ),
        (
            "/api/sessions/s1/attachments/a.png",
            false,
            false,
            Route::SessionAttachment(b"s1", b"a.png"),
        ),
        (
            "/api/sessions/s1/attachments/",
            false,
            false,
            Route::NotFound,
        ),
        (
            "/api/sessions/s1/permissions/r",
            false,
            false,
            Route::SessionPermission(b"s1", b"r"),
        ),
        ("/api/sessions/s1", false, false, Route::Session(b"s1")),
        ("/api/sessions/", false, false, Route::NotFound),
        ("/api/sessions/s1", true, false, Route::WebSocketElsewhere),
        (
            "/api/players/codex/options",
            false,
            false,
            Route::PlayerOptions(b"codex"),
        ),
        ("/api/players//options", false, false, Route::NotFound),
        ("/api/players/codex", false, false, Route::NotFound),
        ("/api/sessions/s1/events", false, false, Route::NotFound),
        ("/api/sessions/s1/events", true, false, Route::Events(b"s1")),
        ("/api/settings", true, false, Route::WebSocketElsewhere),
        ("/", false, false, Route::NotFound),
        ("/", false, true, Route::Shell),
        ("/api/bootstrap", false, true, Route::Bootstrap),
        ("/api/bootstrap", false, false, Route::NotFound),
        (
            "/assets/a.js",
            false,
            true,
            Route::Asset(b"assets/a.js".to_vec()),
        ),
        ("/api/settings/", false, false, Route::NotFound),
    ];
    for (path, ws, web, want) in cases {
        assert_eq!(&match_route(path.as_bytes(), *ws, *web), want, "{path}");
    }
}

#[test]
fn method_allowed_writes_go_405() {
    let mut resp = Response::default();
    assert!(method_allowed("HEAD", &["GET"], &mut resp));
    assert!(!method_allowed("get", &["GET"], &mut resp));
    assert_eq!(resp.status, 405);
    assert_eq!(resp.header("Allow"), Some("GET, HEAD"));
    assert_eq!(resp.text(), "Method Not Allowed\n");
    assert_eq!(resp.header("X-Content-Type-Options"), Some("nosniff"));
    let mut resp = Response::default();
    assert!(!method_allowed("HEAD", &["POST"], &mut resp));
    assert_eq!(resp.header("Allow"), Some("POST"));
    let mut resp = Response::default();
    assert!(!method_allowed("DELETE", &["GET", "PUT"], &mut resp));
    assert_eq!(resp.header("Allow"), Some("GET, PUT, HEAD"));
}
