//! The parts of Go's `net/http` and `net/url` the app server relies on: the request as
//! a Go handler sees it, the checks Go's server makes before calling the handler, and
//! the response a handler writes.

use std::fmt;

use axum::body::{Body, Bytes};
use axum::http::{self, HeaderName, HeaderValue, StatusCode, Version};

use crate::gobytes::trim_space;

/// The request headers, in the order they arrived, names in lower case. Like Go's
/// `http.Header`, all values of one name are kept, in order.
#[derive(Clone, Default)]
pub struct Headers(Vec<(String, Vec<u8>)>);

/// Go's `bufferBeforeChunkingSize`: a body written in one piece longer than this goes
/// out before the handler ends, so Go can't give its length.
const GO_CHUNKING_SIZE: usize = 2048;

/// Headers whose values carry the launch token; `Debug` never shows them.
const SECRET_HEADERS: [&str; 2] = ["authorization", "sec-websocket-protocol"];

impl fmt::Debug for Headers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut list = f.debug_list();
        for (name, value) in &self.0 {
            if SECRET_HEADERS.contains(&name.as_str()) {
                list.entry(&(name, "<redacted>"));
            } else {
                list.entry(&(name, String::from_utf8_lossy(value)));
            }
        }
        list.finish()
    }
}

impl Headers {
    /// Adds one header line. `name` may be in any case.
    pub fn add(&mut self, name: &str, value: impl Into<Vec<u8>>) {
        self.0.push((name.to_ascii_lowercase(), value.into()));
    }

    /// Removes every value of `name`.
    pub fn remove(&mut self, name: &str) {
        let name = name.to_ascii_lowercase();
        self.0.retain(|(n, _)| *n != name);
    }

    /// Every value of `name` (Go's `Header.Values`).
    pub fn values<'a>(&'a self, name: &str) -> impl Iterator<Item = &'a [u8]> + 'a {
        let name = name.to_ascii_lowercase();
        self.0
            .iter()
            .filter(move |(n, _)| *n == name)
            .map(|(_, v)| v.as_slice())
    }

    /// The first value of `name`, or empty (Go's `Header.Get`).
    pub fn get(&self, name: &str) -> &[u8] {
        self.values(name).next().unwrap_or_default()
    }

    /// How many values `name` has; a header sent with an empty value counts.
    pub fn count(&self, name: &str) -> usize {
        self.values(name).count()
    }

    /// Every header name, lower case, once per value.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(n, _)| n.as_str())
    }
}

/// One request, as the server hands it over: the raw request target and headers.
/// Its `Debug` hides the token headers (see [`Headers`]).
#[derive(Debug)]
pub struct Request {
    /// The method as sent (`GET`, or `get`, which Go doesn't treat as `GET`).
    pub method: String,
    /// The request target as sent: `/path?query`, `*` or `http://host/path`.
    pub target: String,
    /// `HTTP/1.0` rather than `HTTP/1.1`.
    pub http10: bool,
    /// The headers, `Host` included.
    pub headers: Headers,
    /// The body.
    pub body: Body,
    /// hyper's request extensions; a WebSocket upgrade needs the connection's
    /// upgrade handle from them. Empty for a request built with [`Request::new`].
    pub extensions: http::Extensions,
}

impl Request {
    /// A request with no headers and an empty body.
    pub fn new(method: &str, target: &str) -> Self {
        Self {
            method: method.to_owned(),
            target: target.to_owned(),
            http10: false,
            headers: Headers::default(),
            body: Body::empty(),
            extensions: http::Extensions::new(),
        }
    }

    /// The request hyper parsed, in this form. hyper has already dropped any `#...`
    /// fragment from the target (see `docs/rust/PORTING.md`).
    pub fn from_http(request: http::Request<Body>) -> Self {
        let (parts, body) = request.into_parts();
        let uri = &parts.uri;
        let path = uri.path_and_query().map_or("", |pq| pq.as_str());
        let target = match (uri.scheme_str(), uri.authority()) {
            (Some(scheme), Some(authority)) => format!("{scheme}://{authority}{path}"),
            // An authority-form target (`CONNECT host:port`).
            (None, Some(authority)) if path.is_empty() => authority.to_string(),
            _ => path.to_owned(),
        };
        let mut headers = Headers::default();
        for (name, value) in &parts.headers {
            headers.add(name.as_str(), value.as_bytes());
        }
        Self {
            method: parts.method.as_str().to_owned(),
            target,
            http10: parts.version == Version::HTTP_10,
            headers,
            body,
            extensions: parts.extensions,
        }
    }
}

/// A response, built up as a Go handler builds one: headers first, then the status
/// and body.
#[derive(Clone, Debug)]
pub struct Response {
    /// The status code.
    pub status: u16,
    /// The headers, in the order they were first set.
    headers: Vec<(String, String)>,
    /// The body. A `HEAD` response's body is dropped when it is sent. `Bytes`, so a UI
    /// file is sent without copying it.
    pub body: Bytes,
}

impl Default for Response {
    fn default() -> Self {
        Self {
            status: 200,
            headers: Vec::new(),
            body: Bytes::new(),
        }
    }
}

impl Response {
    /// Sets `name` to one value (Go's `Header.Set`).
    pub fn set_header(&mut self, name: &str, value: impl Into<String>) {
        let value = value.into();
        match self
            .headers
            .iter_mut()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
        {
            Some(entry) => entry.1 = value,
            None => self.headers.push((name.to_owned(), value)),
        }
    }

    /// Removes `name` (Go's `Header.Del`).
    pub fn remove_header(&mut self, name: &str) {
        self.headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
    }

    /// The value of `name`, if set.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Every header, in the order set.
    pub fn headers(&self) -> &[(String, String)] {
        &self.headers
    }

    /// The body as text, for tests and logs.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// Go's `http.Error`: plain text with a newline, `nosniff`, and no stale length.
    pub fn error(&mut self, text: &str, status: u16) {
        self.remove_header("Content-Length");
        self.set_header("Content-Type", "text/plain; charset=utf-8");
        self.set_header("X-Content-Type-Options", "nosniff");
        self.status = status;
        self.body = Bytes::from(format!("{text}\n"));
    }

    /// Go's `http.NotFound`.
    pub fn not_found(&mut self) {
        self.error("404 page not found", 404);
    }

    /// The response for hyper. Header values that HTTP can't carry make it a 500.
    ///
    /// Go's server sets `Content-Length` itself only when a handler's whole body fits
    /// its 2048-byte buffer. A longer body without the header is sent with an unknown
    /// length, as Go does: chunked on HTTP/1.1, without a length for `HEAD`, and
    /// closed at its end on HTTP/1.0.
    pub fn into_http(self) -> http::Response<Body> {
        let unknown_length =
            self.body.len() > GO_CHUNKING_SIZE && self.header("Content-Length").is_none();
        let body = if unknown_length {
            Body::from_stream(Body::from(self.body).into_data_stream())
        } else {
            Body::from(self.body)
        };
        let mut out = http::Response::new(body);
        *out.status_mut() =
            StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        for (name, value) in self.headers {
            let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_bytes(value.as_bytes()),
            ) else {
                let mut failed = http::Response::new(Body::from("Internal Server Error\n"));
                *failed.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
                return failed;
            };
            out.headers_mut().append(name, value);
        }
        out
    }
}

/// The parts of a request target Go's `url.ParseRequestURI` gives the server.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Target {
    /// `URL.Path`: decoded, so `%2F` is a `/` and the bytes may not be UTF-8.
    pub path: Vec<u8>,
    /// `URL.RawQuery`, not decoded.
    pub raw_query: String,
    /// `URL.Host` for an absolute target (`http://host/path`), which Go then uses
    /// instead of the `Host` header.
    pub host: Option<String>,
}

/// Go's request-target parsing: `url.ParseRequestURI`, except that for `CONNECT` a
/// target not starting with `/` is an authority (Go's `justAuthority`), parsed as
/// `http://<target>`. `None` is an error, which Go's server answers with a bare
/// `400 Bad Request`.
pub(crate) fn parse_request_target(method: &str, target: &str) -> Option<Target> {
    if method == "CONNECT" && !target.starts_with('/') {
        let parsed = parse_target(&format!("http://{target}"))?;
        // Go clears the scheme; the host stays and is used as `r.Host`.
        return Some(parsed);
    }
    parse_target(target)
}

/// Go's `url.ParseRequestURI` as the server uses it. `None` is an error.
pub(crate) fn parse_target(target: &str) -> Option<Target> {
    if target.bytes().any(|b| b < 0x20 || b == 0x7f) || target.is_empty() {
        return None;
    }
    if target == "*" {
        return Some(Target {
            path: b"*".to_vec(),
            raw_query: String::new(),
            host: None,
        });
    }
    let (scheme, mut rest) = split_scheme(target)?;
    let raw_query;
    if rest.ends_with('?') && rest.matches('?').count() == 1 {
        rest = &rest[..rest.len() - 1];
        raw_query = String::new();
    } else {
        let (before, after) = rest.split_once('?').unwrap_or((rest, ""));
        rest = before;
        raw_query = after.to_owned();
    }
    if !rest.starts_with('/') {
        if !scheme.is_empty() {
            // An opaque URL ("http:x"): no path and no host.
            return Some(Target {
                path: Vec::new(),
                raw_query,
                host: None,
            });
        }
        return None;
    }
    let mut host = None;
    if !scheme.is_empty() && rest.starts_with("//") {
        let authority = &rest[2..];
        let (authority, path) = match authority.find('/') {
            Some(i) => (&authority[..i], &authority[i..]),
            None => (authority, ""),
        };
        host = Some(parse_authority(authority)?);
        rest = path;
    }
    Some(Target {
        path: unescape_path(rest)?,
        raw_query,
        host,
    })
}

/// Go's `getScheme`: (scheme, rest), or `None` when the target starts with `:`.
fn split_scheme(raw: &str) -> Option<(&str, &str)> {
    for (i, c) in raw.bytes().enumerate() {
        match c {
            b'a'..=b'z' | b'A'..=b'Z' => {}
            b'0'..=b'9' | b'+' | b'-' | b'.' if i > 0 => {}
            b':' if i == 0 => return None,
            b':' => return Some((&raw[..i], &raw[i + 1..])),
            _ => return Some(("", raw)),
        }
    }
    Some(("", raw))
}

/// The host of an absolute target's authority, after any `user@`. The port, if any,
/// must be digits, and the host may only hold the bytes Go's host check allows. This is
/// stricter than Go in rare cases (see `docs/rust/PORTING.md`); hyper refuses most odd
/// authorities before this runs.
fn parse_authority(authority: &str) -> Option<String> {
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if !host.starts_with('[')
        && let Some((_, port)) = host.rsplit_once(':')
        && !port.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    if host.bytes().any(|b| b == b'%' || !valid_host_byte(b)) {
        return None;
    }
    Some(host.to_owned())
}

/// Go's `unescape(s, encodePath)`: every `%XX` is decoded; a `%` without two hex digits
/// after it is an error.
fn unescape_path(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = hex(*bytes.get(i + 1)?)?;
            let lo = hex(*bytes.get(i + 2)?)?;
            out.push(hi << 4 | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// Go's `httpguts.ValidHostHeader` byte table.
pub(crate) fn valid_host_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'$'
                | b'%'
                | b'&'
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b'-'
                | b'.'
                | b':'
                | b';'
                | b'='
                | b'['
                | b'\''
                | b']'
                | b'_'
                | b'~'
        )
}

/// Go's `strings.EqualFold(s, target)` for an ASCII lower-case `target`: ASCII letters
/// in any case, and the two non-ASCII letters that fold to ASCII, `ſ` (U+017F) for `s`
/// and the Kelvin sign (U+212A) for `k`. Bytes that aren't UTF-8 never match.
pub(crate) fn equal_fold(s: &[u8], target: &str) -> bool {
    let Ok(s) = std::str::from_utf8(s) else {
        return false;
    };
    s.chars().count() == target.len()
        && s.chars().zip(target.chars()).all(|(c, t)| {
            c.to_ascii_lowercase() == t
                || (t == 's' && c == '\u{17f}')
                || (t == 'k' && c == '\u{212a}')
        })
}

/// Go's `strings.TrimSpace` on header bytes (Unicode white space; stops at bytes that
/// aren't UTF-8).
pub(crate) fn go_trim_space(s: &[u8]) -> &[u8] {
    trim_space(s)
}

/// Go's `textproto.TrimString`: drops ASCII space, tab, CR and LF at both ends.
pub(crate) fn trim_ascii(s: &str) -> &str {
    s.trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\r'))
}

/// Go's `hasToken` for the `Expect` header: `token` (ASCII, any case) between
/// separators (space, tab or comma) or the ends.
pub(crate) fn has_token(v: &[u8], token: &str) -> bool {
    let t = token.as_bytes();
    if t.len() > v.len() || t.is_empty() {
        return false;
    }
    if v == t {
        return true;
    }
    let boundary = |b: u8| b == b' ' || b == b',' || b == b'\t';
    (0..=v.len() - t.len()).any(|sp| {
        (sp == 0 || boundary(v[sp - 1]))
            && (sp + t.len() == v.len() || boundary(v[sp + t.len()]))
            && v[sp..sp + t.len()].eq_ignore_ascii_case(t)
    })
}

#[cfg(test)]
#[path = "gohttp_tests.rs"]
mod tests;
