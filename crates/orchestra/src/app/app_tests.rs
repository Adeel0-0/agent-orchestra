//! The request handler, ported from Go's `internal/app/server_test.go` and
//! `ui_test.go`. Each test names the Go test it matches. Where Go checks a 200 from
//! `/api/projects` and the like, these tests use `/api/settings` or
//! `/api/capabilities`, which were ported first.

use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;

use super::test_dir::TestDir;
use super::*;

const TEST_PORT: u16 = 8765;
/// Made up for the tests; not a real secret.
const TEST_TOKEN: &str = "test-launch-token-0123456789abcdef";
const TEST_BASE: &str = "http://127.0.0.1:8765";

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

fn test_web() -> Web {
    Web::from_files([
        (
            "index.html".to_owned(),
            Cow::Borrowed(b"<html><body>inert shell</body></html>".as_slice()),
        ),
        (
            "assets/app.js".to_owned(),
            Cow::Borrowed(br#"console.log("static")"#.as_slice()),
        ),
    ])
}

/// An app on a store in a new temporary folder (Go's `newAPIFixture`).
pub(crate) struct Fixture {
    pub(crate) app: App,
    pub(crate) rt: tokio::runtime::Runtime,
    /// Dropped last, after the app's store is closed.
    pub(crate) dir: TestDir,
}

pub(crate) struct Reply {
    pub(crate) code: u16,
    pub(crate) body: String,
    resp: Response,
}

impl Reply {
    pub(crate) fn header(&self, name: &str) -> &str {
        self.resp.header(name).unwrap_or_default()
    }
}

impl Fixture {
    pub(crate) fn new(name: &str, edit: impl FnOnce(&mut AppConfig)) -> Self {
        let dir = TestDir::new(name);
        let store = Store::open(&dir.path().join("data")).unwrap();
        let mut cfg = AppConfig {
            store,
            port: TEST_PORT,
            token: TEST_TOKEN.to_owned(),
            player_health: None,
            models: None,
            agent_options: None,
            key_present: None,
            folder_picker: None,
            web: None,
            log: None,
            factory: None,
        };
        edit(&mut cfg);
        let app = App::new(cfg).unwrap_or_else(|err| panic!("{err}"));
        Self {
            app,
            rt: runtime(),
            dir,
        }
    }

    /// Go's `newUIFixture`.
    fn ui(name: &str) -> Self {
        Self::new(name, |c| {
            c.web = Some(test_web());
            c.folder_picker = Some(Arc::new(|| Ok("/picked/folder".to_owned())));
        })
    }

    /// Go's `f.do`: Host and Bearer token by default; an empty value in `extra`
    /// removes that header, any other value replaces it.
    pub(crate) fn call(
        &self,
        method: &str,
        target: &str,
        body: Option<&str>,
        extra: &[(&str, &str)],
    ) -> Reply {
        let mut req = Request::new(method, target);
        let mut defaults = vec![
            ("Host", "127.0.0.1:8765".to_owned()),
            ("Authorization", format!("Bearer {TEST_TOKEN}")),
        ];
        if body.is_some() {
            defaults.push(("Content-Type", "application/json".to_owned()));
        }
        for (name, value) in defaults {
            if !extra.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)) {
                req.headers.add(name, value);
            }
        }
        for (name, value) in extra {
            if !value.is_empty() {
                req.headers.add(name, *value);
            }
        }
        if let Some(body) = body {
            req.body = Body::from(body.to_owned());
        }
        let resp = self.rt.block_on(self.app.handle(req));
        Reply {
            code: resp.status,
            body: resp.text(),
            resp,
        }
    }

    pub(crate) fn get(&self, target: &str, extra: &[(&str, &str)]) -> Reply {
        self.call("GET", target, None, extra)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // The fields drop after this, so the store is closed before `dir` is removed.
        let _ = self.app.close();
    }
}

const NO_AUTH: &[(&str, &str)] = &[("Authorization", "")];

fn with_origin(origin: &str) -> [(&str, &str); 2] {
    [("Authorization", ""), ("Origin", origin)]
}

fn nonce_body(nonce: &str) -> String {
    format!(r#"{{"nonce":"{nonce}"}}"#)
}

/// Go: TestAPIHostOriginTokenAndForwardingRestrictions.
#[test]
fn host_origin_token_and_forwarding_restrictions() {
    let f = Fixture::new("security", |_| {});
    let bad_token = format!("bearer {TEST_TOKEN}");
    let long_token = format!("Bearer {TEST_TOKEN}x");
    let cases: Vec<Vec<(&str, &str)>> = vec![
        vec![("Authorization", "")],
        vec![("Authorization", "Bearer wrong")],
        vec![("Authorization", "Bearer ")],
        vec![("Authorization", &bad_token)],
        vec![("Authorization", &long_token)],
        vec![("Host", "evil.test")],
        vec![("Host", "localhost:8765")],
        vec![("Host", "127.0.0.1:1")],
        vec![("Origin", "https://evil.test")],
        vec![("Origin", "null")],
        vec![("Origin", "http://127.0.0.1:8765/")],
        vec![("X-Forwarded-Host", "127.0.0.1:8765")],
        vec![("Forwarded", "host=evil.test")],
        vec![("X-Forwarded-For", "127.0.0.1")],
    ];
    for extra in &cases {
        let r = f.get("/api/projects", extra);
        assert!(r.code == 401 || r.code == 403, "{extra:?} -> {}", r.code);
        assert_eq!(
            r.body, r#"{"error":"Local authorization required"}"#,
            "{extra:?}"
        );
        assert_eq!(r.header("Cache-Control"), "no-store");
        assert_eq!(r.header("Content-Type"), "application/json");
    }
    assert_eq!(f.get("/api/projects", &[("Host", "evil.test")]).code, 403);
    assert_eq!(f.get("/api/projects", NO_AUTH).code, 401);

    // Duplicate Authorization or Origin headers are refused.
    let bearer = format!("Bearer {TEST_TOKEN}");
    let mut req = Request::new("GET", "/api/settings");
    req.headers.add("Host", "127.0.0.1:8765");
    req.headers.add("Authorization", bearer.as_str());
    req.headers.add("Authorization", bearer.as_str());
    assert_eq!(f.rt.block_on(f.app.handle(req)).status, 401);
    let mut req = Request::new("GET", "/api/settings");
    req.headers.add("Host", "127.0.0.1:8765");
    req.headers.add("Authorization", bearer.as_str());
    req.headers.add("Origin", TEST_BASE);
    req.headers.add("Origin", TEST_BASE);
    assert_eq!(f.rt.block_on(f.app.handle(req)).status, 403);

    let r = f.get("/api/settings", &[("Origin", TEST_BASE)]);
    assert_eq!(r.code, 200, "{}", r.body);
    assert_eq!(r.header("X-Content-Type-Options"), "nosniff");
    assert_eq!(r.header("Referrer-Policy"), "no-referrer");
    assert_eq!(r.header("Cache-Control"), "no-store");
    assert_eq!(
        r.header("Content-Security-Policy"),
        "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data: blob:; connect-src 'self' ws://127.0.0.1:8765; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'"
    );
}

/// Go: TestAPIHostOriginTokenAndForwardingRestrictions (a token that isn't ASCII, or
/// matches only in its first bytes, never passes).
#[test]
fn token_must_match_exactly_and_be_ascii() {
    let f = Fixture::new("token-exact", |_| {});
    let prefix = format!("Bearer {}", &TEST_TOKEN[..TEST_TOKEN.len() - 1]);
    let accented = format!("Bearer {}é", &TEST_TOKEN[..TEST_TOKEN.len() - 1]);
    for value in [prefix.as_str(), accented.as_str(), "Bearer  x"] {
        assert_eq!(
            f.get("/api/settings", &[("Authorization", value)]).code,
            401,
            "{value}"
        );
    }
    // A token in the query string never authenticates.
    let target = format!("/api/settings?token={TEST_TOKEN}");
    assert_eq!(f.get(&target, NO_AUTH).code, 401);
}

/// Go: TestAPIValidationErrorsAreCleanAndSecretsAreNotSettings (the settings, 405, 404
/// and API-only parts).
#[test]
fn validation_errors_are_clean_and_secrets_are_not_settings() {
    let f = Fixture::new("validation", |_| {});
    for body in [
        r#"{"api_key":"do-not-store"}"#,
        r#"{"permission":[]}"#,
        r#"{"default_player":{}}"#,
        "not-json",
        "{\"permission\": \"\u{fffd}\"}",
        "[1]",
    ] {
        let r = f.call("PUT", "/api/settings", Some(body), &[]);
        assert_eq!(r.code, 400, "{body} -> {}", r.body);
        assert!(!r.body.contains("do-not-store"));
        assert!(r.body.starts_with(r#"{"error":""#), "{}", r.body);
    }
    let mut req = Request::new("PUT", "/api/settings");
    req.headers.add("Host", "127.0.0.1:8765");
    req.headers
        .add("Authorization", format!("Bearer {TEST_TOKEN}"));
    req.headers.add("Content-Type", "application/json");
    req.body = Body::from(b"{\"permission\": \"\xff\"}".to_vec());
    let r = f.rt.block_on(f.app.handle(req));
    assert_eq!(
        (r.status, r.text().as_str()),
        (400, r#"{"error":"Invalid JSON body"}"#)
    );

    let r = f.call(
        "PUT",
        "/api/settings",
        Some("{}"),
        &[("Content-Type", "text/plain")],
    );
    assert_eq!(
        (r.code, r.body.as_str()),
        (400, r#"{"error":"Expected application/json"}"#)
    );
    let big = format!(r#"{{"permission":"{}"}}"#, "x".repeat(1_100_000));
    let r = f.call("PUT", "/api/settings", Some(&big), &[]);
    assert_eq!(
        (r.code, r.body.as_str()),
        (413, r#"{"error":"Request body exceeds 1048576 bytes"}"#)
    );
    let r = f.call("DELETE", "/api/projects", None, &[]);
    assert_eq!((r.code, r.header("Allow")), (405, "GET, POST, HEAD"));
    assert_eq!(r.body, "Method Not Allowed\n");
    assert_eq!(f.get("/api/nothing", &[]).code, 404);
    // The UI routes do not exist in API-only mode.
    let r = f.call("POST", "/api/bootstrap", Some(r#"{"nonce":"x"}"#), &[]);
    assert_eq!(r.code, 404);
    assert_eq!(f.get("/", NO_AUTH).code, 401);
}

/// Go: TestAPIProjectSessionSettingsAndDiffEndpoints (the settings part) and
/// TestAPIPlayersCombinesHealthAndCatalog (`openrouter_key_present`).
#[test]
fn settings_round_trip_and_report_the_key() {
    let f = Fixture::new("settings", |c| c.key_present = Some(Arc::new(|| true)));
    let r = f.get("/api/settings", &[]);
    assert_eq!(
        r.body,
        r#"{"default_player":"codex","permission":"edit","openrouter_key_present":true}"#
    );
    let r = f.call(
        "PUT",
        "/api/settings",
        Some(r#"{"permission":"full"}"#),
        &[],
    );
    assert_eq!(r.code, 200);
    assert_eq!(
        r.body,
        r#"{"default_player":"codex","permission":"full","openrouter_key_present":true}"#
    );
    let r = f.call(
        "PUT",
        "/api/settings",
        Some(r#"{"permission":"root"}"#),
        &[],
    );
    assert_eq!(r.body, r#"{"error":"Unknown player or permission mode"}"#);
    let r = f.call("HEAD", "/api/settings", None, &[]);
    assert_eq!(r.code, 200);
    let r = f.call("POST", "/api/settings", None, &[]);
    assert_eq!((r.code, r.header("Allow")), (405, "GET, PUT, HEAD"));
}

/// Go: TestAPIUnexpectedHandlerErrorIsServerError, for a closed store: a bare 500 that
/// leaks nothing, and a log line.
#[test]
fn unexpected_handler_error_is_server_error() {
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&lines);
    let f = Fixture::new("internal", move |c| {
        c.log = Some(Arc::new(move |line: &str| {
            sink.lock().unwrap().push(line.to_owned())
        }));
    });
    f.app.close().unwrap();
    let r = f.get("/api/settings", &[]);
    assert_eq!((r.code, r.body.as_str()), (500, "Internal Server Error\n"));
    assert_eq!(r.header("Content-Type"), "text/plain; charset=utf-8");
    let lines = lines.lock().unwrap();
    assert_eq!(
        lines.as_slice(),
        ["orchestra app: GET /api/settings failed: store is closed"]
    );
    assert!(!lines[0].contains(TEST_TOKEN));
}

/// Go: TestWebSocketUnauthenticatedOrCrossOriginIsRejectedBeforeAccept.
#[test]
fn websocket_unauthenticated_or_cross_origin_is_rejected() {
    let f = Fixture::new("websocket", |_| {});
    let good = format!("orchestra, orchestra.token.{TEST_TOKEN}");
    let no_offer = format!("orchestra.token.{TEST_TOKEN}");
    let two = format!("orchestra, orchestra.token.{TEST_TOKEN}, orchestra.token.other");
    let upgrade = [
        ("Connection", "Upgrade"),
        ("Upgrade", "websocket"),
        ("Authorization", ""),
    ];
    let cases: Vec<Vec<(&str, &str)>> = vec![
        vec![],
        vec![
            ("Origin", "https://evil.test"),
            ("Sec-WebSocket-Protocol", &good),
        ],
        vec![("Sec-WebSocket-Protocol", &no_offer)],
        vec![("Sec-WebSocket-Protocol", &two)],
    ];
    for extra in cases {
        let all: Vec<_> = upgrade
            .iter()
            .copied()
            .chain(extra.iter().copied())
            .collect();
        let r = f.get("/api/sessions/x/events", &all);
        assert_eq!(r.code, 403, "{extra:?}");
        assert_eq!(r.body, r#"{"error":"Local authorization required"}"#);
    }
    // The subprotocol credential never authenticates plain HTTP.
    let r = f.get(
        "/api/settings",
        &[("Authorization", ""), ("Sec-WebSocket-Protocol", &good)],
    );
    assert_eq!(r.code, 401);
    // An accepted credential on the events route of an unknown session is rejected.
    let all: Vec<_> = upgrade
        .iter()
        .copied()
        .chain([("Sec-WebSocket-Protocol", good.as_str())])
        .collect();
    let r = f.get("/api/sessions/x/events", &all);
    assert_eq!(
        (r.code, r.body.as_str()),
        (403, r#"{"error":"WebSocket rejected"}"#)
    );
}

/// Go: TestUIStaticShellIsPublicButNeverContainsLaunchToken.
#[test]
fn ui_static_shell_is_public_but_never_contains_launch_token() {
    let f = Fixture::ui("shell");
    let shell = f.get("/", NO_AUTH);
    assert_eq!(shell.code, 200);
    assert!(!shell.body.contains(TEST_TOKEN) && shell.body.contains("inert shell"));
    assert!(
        shell
            .header("Content-Security-Policy")
            .contains("default-src 'self'")
    );
    assert_eq!(shell.header("Content-Type"), "text/html; charset=utf-8");
    let js = f.get("/assets/app.js", NO_AUTH);
    assert_eq!(js.code, 200);
    assert!(js.header("Content-Type").starts_with("text/javascript"));
    let head = f.call("HEAD", "/assets/app.js", None, NO_AUTH);
    assert_eq!(head.code, 200);
    assert!(head.body.is_empty());
    assert_eq!(head.header("Content-Length"), "21");
    assert_eq!(f.get("/api/projects", NO_AUTH).code, 401);
    assert_eq!(
        f.get("/", &[("Authorization", ""), ("Host", "evil.test")])
            .code,
        403
    );
    for path in [
        "/assets/../orchestra.db",
        "/assets/",
        "/assets/missing.js",
        "/index.html",
        "/assets/%2e%2e/index.html",
    ] {
        let r = f.get(path, NO_AUTH);
        assert_ne!(r.code, 200, "{path} served: {}", r.body);
    }
    assert_eq!(f.call("POST", "/assets/app.js", None, NO_AUTH).code, 401);
}

/// Go: TestUINonceIsSingleUseAndRequiresExactOrigin.
#[test]
fn ui_nonce_is_single_use_and_requires_exact_origin() {
    let f = Fixture::ui("nonce");
    let nonce = f.app.bootstrap().issue(BOOTSTRAP_TTL).unwrap();
    let body = nonce_body(&nonce);
    let r = f.call("POST", "/api/bootstrap", Some(&body), NO_AUTH);
    assert_eq!(
        (r.code, r.body.as_str()),
        (403, r#"{"error":"Local browser Origin required"}"#)
    );
    let r = f.call(
        "POST",
        "/api/bootstrap",
        Some(&body),
        &with_origin(TEST_BASE),
    );
    assert_eq!(r.code, 200);
    assert_eq!(r.body, format!(r#"{{"token":"{TEST_TOKEN}"}}"#));
    let r = f.call(
        "POST",
        "/api/bootstrap",
        Some(&body),
        &with_origin(TEST_BASE),
    );
    assert_eq!(r.code, 401);
    assert_eq!(
        r.body,
        r#"{"error":"Bootstrap expired or already used. Reopen Orchestra from the launcher."}"#
    );
}

/// Go: TestUIExpiredNonceAndQueryTokenCannotAuthenticate.
#[test]
fn ui_expired_nonce_and_query_token_cannot_authenticate() {
    let f = Fixture::ui("expired");
    let nonce = f.app.bootstrap().issue(Duration::ZERO).unwrap();
    let r = f.call(
        "POST",
        "/api/bootstrap",
        Some(&nonce_body(&nonce)),
        &with_origin(TEST_BASE),
    );
    assert_eq!(r.code, 401);
    let target = format!("/api/projects?token={TEST_TOKEN}");
    assert_eq!(f.get(&target, NO_AUTH).code, 401);
    assert_eq!(f.get("/api/bootstrap?nonce=x", NO_AUTH).code, 401);
    let long = format!(r#"{{"nonce":"{}"}}"#, "x".repeat(129));
    for body in [
        r#"{"nonce":"short"}"#,
        long.as_str(),
        r#"{"nonce":5}"#,
        r#"{"nonce":null}"#,
    ] {
        let r = f.call(
            "POST",
            "/api/bootstrap",
            Some(body),
            &with_origin(TEST_BASE),
        );
        assert_eq!(r.code, 401, "{body}");
    }
}

/// Go: TestUINativePickerRequiresAPIAuth.
#[test]
fn ui_native_picker_requires_api_auth() {
    let f = Fixture::ui("picker");
    assert_eq!(
        f.call("POST", "/api/folders/pick", Some("{}"), NO_AUTH)
            .code,
        401
    );
    let r = f.call("POST", "/api/folders/pick", Some("{}"), &[]);
    assert_eq!(
        (r.code, r.body.as_str()),
        (200, r#"{"path":"/picked/folder"}"#)
    );
    assert_eq!(
        f.get("/api/capabilities", &[]).body,
        r#"{"native_folder_picker":true}"#
    );
    let api = Fixture::new("no-picker", |_| {});
    assert_eq!(
        api.get("/api/capabilities", &[]).body,
        r#"{"native_folder_picker":false}"#
    );
    let r = api.call("POST", "/api/folders/pick", Some("{}"), &[]);
    assert_eq!(
        (r.code, r.body.as_str()),
        (
            400,
            r#"{"error":"Native folder picker is unavailable; enter the folder path."}"#
        )
    );
    let r = api.call("POST", "/api/folders/pick", Some(r#"{"x":1}"#), &[]);
    assert_eq!(r.body, r#"{"error":"Unexpected request fields"}"#);
}

/// Go: TestUIConcurrentNonceExchangeHasExactlyOneWinner.
#[test]
fn ui_concurrent_nonce_exchange_has_exactly_one_winner() {
    let f = Fixture::ui("race");
    let nonce = f.app.bootstrap().issue(BOOTSTRAP_TTL).unwrap();
    let body = nonce_body(&nonce);
    let mut codes = f.rt.block_on(async {
        let tasks: Vec<_> = (0..8)
            .map(|_| {
                let app = f.app.clone();
                let body = body.clone();
                tokio::spawn(async move {
                    let mut req = Request::new("POST", "/api/bootstrap");
                    req.headers.add("Host", "127.0.0.1:8765");
                    req.headers.add("Origin", TEST_BASE);
                    req.headers.add("Content-Type", "application/json");
                    req.body = Body::from(body);
                    app.handle(req).await.status
                })
            })
            .collect();
        let mut codes = Vec::new();
        for task in tasks {
            codes.push(task.await.unwrap());
        }
        codes
    });
    codes.sort_unstable();
    assert_eq!(codes, [200, 401, 401, 401, 401, 401, 401, 401]);
}

/// Go: TestUIForeignOriginAndOversizedExchangeCannotConsumeNonce.
#[test]
fn ui_foreign_origin_and_oversized_exchange_cannot_consume_nonce() {
    let f = Fixture::ui("foreign");
    let nonce = f.app.bootstrap().issue(BOOTSTRAP_TTL).unwrap();
    let body = nonce_body(&nonce);
    let r = f.call(
        "POST",
        "/api/bootstrap",
        Some(&body),
        &with_origin("https://foreign.example"),
    );
    assert_eq!(r.code, 403);
    let padded = format!(r#"{{"nonce":"{nonce}","padding":"{}"}}"#, "x".repeat(1200));
    let r = f.call(
        "POST",
        "/api/bootstrap",
        Some(&padded),
        &with_origin(TEST_BASE),
    );
    assert_eq!(
        (r.code, r.body.as_str()),
        (413, r#"{"error":"Request body exceeds 1024 bytes"}"#)
    );
    let r = f.call(
        "POST",
        "/api/bootstrap",
        Some(&body),
        &with_origin(TEST_BASE),
    );
    assert_eq!(r.code, 200);
}

/// Go: TestUIMissingAssetsAreRefused.
#[test]
fn ui_missing_assets_are_refused() {
    let dir = TestDir::new("missing");
    let store = Store::open(&dir.path().join("data")).unwrap();
    let only_index = Web::from_files([("index.html".to_owned(), Cow::Borrowed(b"x".as_slice()))]);
    let err = App::new(AppConfig {
        store,
        port: TEST_PORT,
        token: TEST_TOKEN.to_owned(),
        player_health: None,
        models: None,
        agent_options: None,
        key_present: None,
        folder_picker: None,
        web: Some(only_index),
        log: None,
        factory: None,
    })
    .err();
    assert!(
        matches!(err, Some(NewAppError::UiAssetsMissing(_))),
        "{err:?}"
    );
}

/// Go's `New` checks (no Go test of its own): port 0, a short or non-ASCII token, and an
/// empty token that makes a new 43-character one.
#[test]
fn new_rejects_bad_port_and_token() {
    let dir = TestDir::new("config");
    let root = dir.path();
    for (port, token, want) in [
        (0, TEST_TOKEN, "Expected a bound loopback port"),
        (
            TEST_PORT,
            "short",
            "Launch token must contain at least 24 ASCII characters",
        ),
        (
            TEST_PORT,
            "ééééééééééééééééééééééééé",
            "Launch token must contain at least 24 ASCII characters",
        ),
    ] {
        let store = crate::store::tests::open_store(&root.join("data"));
        let err = App::new(AppConfig {
            store,
            port,
            token: token.to_owned(),
            player_health: None,
            models: None,
            agent_options: None,
            key_present: None,
            folder_picker: None,
            web: None,
            log: None,
            factory: None,
        })
        .err()
        .map(|e| e.to_string());
        assert_eq!(err.as_deref(), Some(want));
    }
    let store = crate::store::tests::open_store(&root.join("data"));
    let app = App::new(AppConfig {
        store,
        port: TEST_PORT,
        token: String::new(),
        player_health: None,
        models: None,
        agent_options: None,
        key_present: None,
        folder_picker: None,
        web: None,
        log: None,
        factory: None,
    })
    .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(app.token().len(), 43);
    app.close().unwrap();
}

/// Go's `net/http` checks before the handler (measured over real HTTP in
/// `tests/parity/app_test.go`).
#[test]
fn go_server_checks_run_before_security() {
    let f = Fixture::new("server-checks", |_| {});
    let r = f.get("/a%zz", &[]);
    assert_eq!((r.code, r.body.as_str()), (400, "400 Bad Request"));
    assert_eq!(r.header("Connection"), "close");
    let mut req = Request::new("GET", "/api/settings");
    req.headers.add("Host", "127.0.0.1:8765");
    req.headers.add("Host", "127.0.0.1:8765");
    assert_eq!(f.rt.block_on(f.app.handle(req)).text(), "400 Bad Request");
    let r = f.get("/api/settings", &[("Host", "")]);
    assert_eq!(r.body, "400 Bad Request: missing required Host header");
    let r = f.get("/api/settings", &[("Host", "a b")]);
    assert_eq!(r.body, "400 Bad Request: malformed Host header");
    let r = f.get("/api/settings", &[("Expect", "nothing")]);
    assert_eq!((r.code, r.header("Connection")), (417, "close"));
    assert_eq!(
        f.get("/api/settings", &[("Expect", "100-continue")]).code,
        200
    );
    let r = f.call("OPTIONS", "*", None, NO_AUTH);
    assert_eq!((r.code, r.header("Content-Length")), (200, "0"));
    // An absolute target's host replaces the Host header, as in Go.
    let r = f.get(
        "http://127.0.0.1:8765/api/settings",
        &[("Host", "evil.test")],
    );
    assert_eq!(r.code, 200);
    let r = f.get("http://evil.test/api/settings", &[]);
    assert_eq!(r.code, 403);
}

/// The security review: `Debug` output never shows the launch token, the WebSocket
/// credential or a nonce.
#[test]
fn debug_output_hides_secrets() {
    let mut req = Request::new("GET", "/api/settings");
    req.headers
        .add("Authorization", format!("Bearer {TEST_TOKEN}"));
    req.headers.add(
        "Sec-WebSocket-Protocol",
        format!("orchestra, orchestra.token.{TEST_TOKEN}"),
    );
    req.headers.add("Origin", TEST_BASE);
    let shown = format!("{req:?}");
    assert!(!shown.contains(TEST_TOKEN), "{shown}");
    assert!(shown.contains(TEST_BASE), "{shown}");
    let nonces = BootstrapTokens::new();
    let nonce = nonces.issue(BOOTSTRAP_TTL).unwrap();
    let shown = format!("{nonces:?}");
    assert!(!shown.contains(&nonce), "{shown}");
    assert!(shown.contains("nonces: 1"), "{shown}");
}

/// Go's `justAuthority`: `CONNECT host:port` uses the authority as the host, so it
/// reaches the token check (401), as in Go (compared in `tests/parity`).
#[test]
fn connect_with_an_authority_is_checked_like_go() {
    let f = Fixture::new("connect", |_| {});
    let r = f.call(
        "CONNECT",
        "127.0.0.1:8765",
        None,
        &[("Host", ""), ("Authorization", "")],
    );
    assert_eq!(r.code, 401, "{}", r.body);
    let r = f.call("CONNECT", "evil.test:80", None, &[("Host", "")]);
    assert_eq!(r.code, 403, "{}", r.body);
}

/// The security review: one folder dialog at a time. A second pick waits for the first
/// dialog to close instead of opening another.
#[test]
fn folder_picks_run_one_at_a_time() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let open = Arc::new(AtomicUsize::new(0));
    let most = Arc::new(AtomicUsize::new(0));
    let (o, m) = (Arc::clone(&open), Arc::clone(&most));
    let f = Fixture::new("picker-serial", move |c| {
        c.folder_picker = Some(Arc::new(move || {
            let now = o.fetch_add(1, Ordering::SeqCst) + 1;
            m.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(100));
            o.fetch_sub(1, Ordering::SeqCst);
            Ok(String::new())
        }));
    });
    let codes = f.rt.block_on(async {
        let tasks: Vec<_> = (0..3)
            .map(|_| {
                let app = f.app.clone();
                tokio::spawn(async move {
                    let mut req = Request::new("POST", "/api/folders/pick");
                    req.headers.add("Host", "127.0.0.1:8765");
                    req.headers
                        .add("Authorization", format!("Bearer {TEST_TOKEN}"));
                    req.headers.add("Content-Type", "application/json");
                    req.body = Body::from("{}");
                    let resp = app.handle(req).await;
                    (resp.status, resp.text())
                })
            })
            .collect();
        let mut out = Vec::new();
        for task in tasks {
            out.push(task.await.unwrap());
        }
        out
    });
    for (code, body) in codes {
        assert_eq!((code, body.as_str()), (200, r#"{"path":null}"#));
    }
    assert_eq!(most.load(Ordering::SeqCst), 1);
}
