//! The loopback and launch-token checks, copied from Go's `internal/app/security.go`.
//!
//! - `Host` must be exactly `127.0.0.1:<port>`; an `Origin`, if sent, must be exactly
//!   `http://127.0.0.1:<port>` and sent once; `Forwarded` and `X-Forwarded-*` are
//!   refused.
//! - The token comes from exactly one `Authorization: Bearer <token>` header or, for a
//!   WebSocket upgrade only, from one `Sec-WebSocket-Protocol` header offering both
//!   `orchestra` and exactly one `orchestra.token.<token>`. It is compared in constant
//!   time and never read from the URL.
//! - Public UI requests (the shell, assets and the nonce exchange) skip the token but
//!   never the authority checks.

use super::gohttp::{Headers, Response, equal_fold, go_trim_space};

/// What the security check needs to know about a request.
pub(crate) struct Head<'a> {
    pub method: &'a str,
    /// Go's `r.URL.Path` (decoded).
    pub path: &'a [u8],
    /// Go's `r.Host`.
    pub host: &'a [u8],
    pub headers: &'a Headers,
}

/// Go's `localSecurity`.
pub(crate) struct Security {
    token: String,
    host: String,
    origin: String,
    csp: String,
    /// The UI is served, so its public requests need no token.
    public_ui: bool,
}

/// Go's rejection body, for both 401 and 403.
const REJECTED: &str = r#"{"error":"Local authorization required"}"#;

impl Security {
    pub(crate) fn new(port: u16, token: &str, public_ui: bool) -> Self {
        let host = format!("127.0.0.1:{port}");
        Self {
            token: token.to_owned(),
            origin: format!("http://{host}"),
            // blob: images are pasted pictures and attachments the page fetched with
            // the launch token; only the page's own script can create blob URLs.
            csp: format!(
                "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data: blob:; connect-src 'self' ws://{host}; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'"
            ),
            host,
            public_ui,
        }
    }

    /// `http://127.0.0.1:<port>`.
    pub(crate) fn origin(&self) -> &str {
        &self.origin
    }

    /// Go's `localSecurity.ServeHTTP` before `next`: `Err` is the rejection to send;
    /// `Ok` means the request may go on, with the security headers set on `resp`.
    pub(crate) fn check(&self, head: &Head<'_>, resp: &mut Response) -> Result<(), Response> {
        let websocket = is_websocket(head.headers);
        let authority = self.authority_ok(head);
        let authenticated = Self::supplied_token(head.headers, websocket).is_some_and(|supplied| {
            !supplied.is_empty()
                && supplied.is_ascii()
                && constant_time_eq(supplied, self.token.as_bytes())
        });
        let public = !websocket && self.public_ui && public_ui_request(head.method, head.path);
        if !authority || !(authenticated || public) {
            let mut rejected = Response::default();
            rejected.set_header("Content-Type", "application/json");
            rejected.set_header("Cache-Control", "no-store");
            // A WebSocket closed before accept is an HTTP 403, as with uvicorn.
            rejected.status = if !authority || websocket { 403 } else { 401 };
            rejected.body = axum::body::Bytes::from_static(REJECTED.as_bytes());
            return Err(rejected);
        }
        resp.set_header("Cache-Control", "no-store");
        resp.set_header("X-Content-Type-Options", "nosniff");
        resp.set_header("Referrer-Policy", "no-referrer");
        resp.set_header("Content-Security-Policy", self.csp.clone());
        Ok(())
    }

    fn authority_ok(&self, head: &Head<'_>) -> bool {
        if head.host != self.host.as_bytes() {
            return false;
        }
        let origins = head.headers.count("origin");
        if origins > 0 && (origins != 1 || head.headers.get("origin") != self.origin.as_bytes()) {
            return false;
        }
        !head
            .headers
            .names()
            .any(|name| name == "forwarded" || name.starts_with("x-forwarded-"))
    }

    /// The token from one `Authorization: Bearer` header, or for a WebSocket from the
    /// one `Sec-WebSocket-Protocol` header (Go's `suppliedToken`). `None` is Go's "".
    fn supplied_token(headers: &Headers, websocket: bool) -> Option<&[u8]> {
        let mut auth = headers.values("authorization");
        if let (Some(first), None) = (auth.next(), auth.next())
            && let Some(token) = first.strip_prefix(b"Bearer ")
            && !token.is_empty()
        {
            return Some(token);
        }
        if !websocket {
            return None;
        }
        let mut protocols = headers.values("sec-websocket-protocol");
        let (Some(protocols), None) = (protocols.next(), protocols.next()) else {
            return None;
        };
        let mut offered = false;
        let mut tokens = Vec::new();
        for part in protocols.split(|&b| b == b',') {
            let part = go_trim_space(part);
            if part == b"orchestra" {
                offered = true;
            }
            if let Some(token) = part.strip_prefix(b"orchestra.token.") {
                tokens.push(token);
            }
        }
        match tokens.as_slice() {
            [token] if offered => Some(token),
            _ => None,
        }
    }
}

/// Go's `isWebSocket`: a `Connection` header with the token `upgrade` and an `Upgrade`
/// header (the first) that is `websocket`, both in any case.
pub(crate) fn is_websocket(headers: &Headers) -> bool {
    headers.values("connection").any(|v| {
        v.split(|&b| b == b',')
            .any(|part| equal_fold(go_trim_space(part), "upgrade"))
    }) && equal_fold(headers.get("upgrade"), "websocket")
}

/// Go's `publicUIRequest`: `GET`/`HEAD` of `/` and `/assets/*`, and `POST
/// /api/bootstrap`.
pub(crate) fn public_ui_request(method: &str, path: &[u8]) -> bool {
    if (method == "GET" || method == "HEAD") && (path == b"/" || path.starts_with(b"/assets/")) {
        return true;
    }
    path == b"/api/bootstrap" && method == "POST"
}

/// Go's `subtle.ConstantTimeCompare(a, b) == 1`: different lengths fail at once; equal
/// lengths are compared without stopping at the first difference.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let diff = a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y));
    std::hint::black_box(diff) == 0
}

#[cfg(test)]
#[path = "security_tests.rs"]
mod tests;
