//! The security helpers, from Go's `internal/app/security.go`. The full check is
//! tested through the handler in `app_tests.rs`.

use super::*;

fn headers(pairs: &[(&str, &str)]) -> Headers {
    let mut h = Headers::default();
    for (name, value) in pairs {
        h.add(name, *value);
    }
    h
}

/// Go: TestWebSocketUnauthenticatedOrCrossOriginIsRejectedBeforeAccept (`isWebSocket`).
#[test]
fn is_websocket_follows_go() {
    assert!(is_websocket(&headers(&[
        ("Connection", "keep-alive, Upgrade"),
        ("Upgrade", "WebSocket")
    ])));
    assert!(is_websocket(&headers(&[
        ("Connection", "x"),
        ("Connection", "upgrade"),
        ("Upgrade", "webſocket")
    ])));
    assert!(!is_websocket(&headers(&[("Connection", "upgrade")])));
    assert!(!is_websocket(&headers(&[("Upgrade", "websocket")])));
    assert!(!is_websocket(&headers(&[
        ("Connection", "upgrades"),
        ("Upgrade", "websocket")
    ])));
    // Only the first Upgrade value counts.
    assert!(!is_websocket(&headers(&[
        ("Connection", "upgrade"),
        ("Upgrade", "h2c"),
        ("Upgrade", "websocket")
    ])));
}

#[test]
fn public_ui_requests_follow_go() {
    assert!(public_ui_request("GET", b"/"));
    assert!(public_ui_request("HEAD", b"/assets/x"));
    assert!(public_ui_request("POST", b"/api/bootstrap"));
    assert!(!public_ui_request("POST", b"/"));
    assert!(!public_ui_request("GET", b"/api/bootstrap"));
    assert!(!public_ui_request("GET", b"/assets"));
    assert!(!public_ui_request("get", b"/"));
}

#[test]
fn constant_time_eq_compares_whole_values() {
    assert!(constant_time_eq(b"abc", b"abc"));
    assert!(!constant_time_eq(b"abc", b"abd"));
    assert!(!constant_time_eq(b"abc", b"ab"));
    assert!(constant_time_eq(b"", b""));
}
