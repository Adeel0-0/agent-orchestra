//! The session event stream over WebSocket: Go's `events` handler in
//! `internal/app/server.go`, with the handshake checks of the `coder/websocket`
//! package it uses (`websocket.Accept`, v1.8.13).
//!
//! `GET /api/sessions/<sid>/events?after=<seq>` (after the security check, which needs
//! the token in the `orchestra.token.*` subprotocol or a Bearer header) replays the
//! journal after `seq`, then sends live records, one text message each. Client
//! messages are read and ignored. A subscriber that falls behind, and every stream at
//! shutdown, is closed with 1013 (`TryAgainLater`) "Reconnect with last received seq".
//!
//! A ping is answered before the next client message is read, and the pong gets 5 s to
//! be written, or the connection is dropped: `coder/websocket` writes the pong from its
//! read loop with a 5 s limit and closes the connection when it runs out. So a client
//! that sends pings but never reads can't make the server read (and queue pongs)
//! without end.
//!
//! Each step refuses as Go does, in Go's order: the app is shutting down, `after` is not
//! a number, or the session or offset is unknown: 403 `{"error":"WebSocket rejected"}`;
//! then `coder/websocket`'s own checks, answered with its plain-text errors.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use axum::extract::FromRequestParts;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::http::{self, HeaderValue, header};
use tokio::sync::watch;

use super::gohttp::{equal_fold, go_trim_space};
use super::hub::{NextError, Subscription};
use super::{ApiError, App, Headers, Response, blocking, reject_websocket};
use crate::gojson::Value;
use crate::store::Record;

/// The largest message a client may send (`coder/websocket`'s default read limit).
const READ_LIMIT: usize = 32768;

/// How long a close handshake may take each way (`coder/websocket`'s 5 s).
const CLOSE_WAIT: Duration = Duration::from_secs(5);

/// How long a pong may take to write (`coder/websocket`'s `writeControl`, 5 s).
const CONTROL_WAIT: Duration = Duration::from_secs(5);

/// Go's `websocket.StatusTryAgainLater`.
const TRY_AGAIN_LATER: u16 = 1013;

/// Go's `websocket.StatusMessageTooBig`.
const MESSAGE_TOO_BIG: u16 = 1009;

/// The close reason Go sends a subscriber that must reconnect.
const RECONNECT: &str = "Reconnect with last received seq";

/// The parts of the request the events handler reads.
pub(crate) struct Upgrade<'a> {
    pub(crate) method: &'a str,
    pub(crate) http10: bool,
    pub(crate) headers: &'a Headers,
    /// Go's `URL.RawQuery`.
    pub(crate) raw_query: &'a str,
    /// hyper's request extensions, which hold the connection's upgrade.
    pub(crate) extensions: http::Extensions,
}

impl App {
    /// Go's `events`: refuses, or answers `101` and streams the session on the
    /// upgraded connection. `resp` already has the security headers.
    pub(super) async fn events(&self, sid: &[u8], up: Upgrade<'_>, mut resp: Response) -> Response {
        let Some(open) = self.inner.streams.open() else {
            reject_websocket(&mut resp);
            return resp;
        };
        let Some(after) = after_param(up.raw_query) else {
            reject_websocket(&mut resp);
            return resp;
        };
        let Some(sub) = self.subscribe(sid, after).await else {
            reject_websocket(&mut resp);
            return resp;
        };
        if let Err(refusal) = verify_client_request(up.method, up.http10, up.headers) {
            if refusal.version {
                resp.set_header("Sec-WebSocket-Version", "13");
            }
            resp.error(&refusal.text, refusal.status);
            return resp;
        }
        let protocol = select_subprotocol(up.headers);
        let Some(ws) = websocket_upgrade(up.headers, up.extensions).await else {
            // Go: a ResponseWriter that can't be hijacked.
            resp.error("Not Implemented", 501);
            return resp;
        };
        let upgraded = ws
            .max_message_size(READ_LIMIT)
            .max_frame_size(READ_LIMIT)
            .on_upgrade(move |socket| stream(socket, sub, open));
        resp.status = 101;
        resp.set_header("Upgrade", "websocket");
        resp.set_header("Connection", "Upgrade");
        if let Some(accept) = upgraded
            .headers()
            .get(header::SEC_WEBSOCKET_ACCEPT)
            .and_then(|v| v.to_str().ok())
        {
            resp.set_header("Sec-WebSocket-Accept", accept);
        }
        if let Some(protocol) = protocol {
            resp.set_header("Sec-WebSocket-Protocol", protocol);
        }
        resp
    }

    /// Go's `Manager.Subscribe`, off the async runtime; `None` for any error.
    async fn subscribe(&self, sid: &[u8], after: i64) -> Option<Subscription> {
        // A session id that isn't UTF-8 names no session, as in Go.
        let sid = std::str::from_utf8(sid).ok()?.to_owned();
        let hub = Arc::clone(&self.inner.hub);
        let store = Arc::clone(&self.inner.store);
        blocking(move || hub.subscribe(&store, &sid, after))
            .await
            .ok()?
            .ok()
    }

    /// Go's `Manager.Publish` for an event without a player snapshot: journals it and
    /// sends it to the session's subscribers. It blocks: call it off the async runtime.
    ///
    /// # Errors
    ///
    /// [`ApiError::NotFound`] for an unknown session, or a store error.
    pub fn publish(&self, sid: &str, event: &BTreeMap<String, Value>) -> Result<Record, ApiError> {
        self.inner.hub.publish(&self.inner.store, sid, event)
    }

    /// Up to `limit` journal records of `sid` after seq `after` (Go: `Store.Events`).
    /// It blocks.
    ///
    /// # Errors
    ///
    /// [`ApiError::NotFound`] for an unknown session, or a store error.
    pub fn journal(&self, sid: &str, after: i64, limit: i64) -> Result<Vec<Record>, ApiError> {
        super::hub::with_store(&self.inner.store, |store| store.events(sid, after, limit))
    }

    /// The streams part of Go's `App.Close`: drops every subscriber (each stream closes
    /// with `TryAgainLater`), refuses new streams, and waits up to 10 s for open ones.
    pub async fn close_streams(&self) {
        self.close_hub();
        if !self
            .inner
            .streams
            .wait(super::server::STREAMS_SHUTDOWN_WAIT)
            .await
            && let Some(log) = &self.inner.log
        {
            log("orchestra app: event streams still closing at shutdown");
        }
    }

    /// Go's `Manager.Close` and `wsClosed = true`.
    pub(super) fn close_hub(&self) {
        self.inner.hub.close();
        self.inner.streams.close();
    }
}

/// The open event streams (Go's `ws` `WaitGroup` and `wsClosed`).
pub(crate) struct Streams(Arc<watch::Sender<StreamCount>>);

#[derive(Debug, Default, Clone, Copy)]
struct StreamCount {
    closed: bool,
    open: usize,
}

impl Streams {
    pub(crate) fn new() -> Self {
        Self(Arc::new(watch::Sender::new(StreamCount::default())))
    }

    /// Counts one more stream, or `None` once closed.
    fn open(&self) -> Option<StreamGuard> {
        let mut opened = false;
        self.0.send_if_modified(|count| {
            if !count.closed {
                count.open += 1;
                opened = true;
            }
            opened
        });
        opened.then(|| StreamGuard(Arc::clone(&self.0)))
    }

    fn close(&self) {
        self.0.send_modify(|count| count.closed = true);
    }

    /// Whether every stream ended within `limit`.
    async fn wait(&self, limit: Duration) -> bool {
        let mut rx = self.0.subscribe();
        matches!(
            tokio::time::timeout(limit, rx.wait_for(|count| count.open == 0)).await,
            Ok(Ok(_))
        )
    }
}

/// One open stream, from the handler's start to the connection's end.
struct StreamGuard(Arc<watch::Sender<StreamCount>>);

impl Drop for StreamGuard {
    fn drop(&mut self) {
        self.0
            .send_modify(|count| count.open = count.open.saturating_sub(1));
    }
}

/// Go's `strconv.ParseInt` of the first `after` value in `url.ParseQuery`, or of "0"
/// when there is none. `None` is a refusal.
pub(crate) fn after_param(raw_query: &str) -> Option<i64> {
    let raw = query_value(raw_query, "after").unwrap_or_else(|| b"0".to_vec());
    std::str::from_utf8(&raw).ok()?.parse().ok()
}

/// The first value of `name` as Go's `url.ParseQuery` reads it: pairs split on `&`,
/// those with a `;` or a bad escape skipped, keys and values unescaped (`+` is a
/// space). Go 1.22's default has no limit on the number of pairs.
pub(crate) fn query_value(raw_query: &str, name: &str) -> Option<Vec<u8>> {
    raw_query
        .split('&')
        .filter(|pair| !pair.is_empty() && !pair.contains(';'))
        .find_map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let key = query_unescape(key)?;
            let value = query_unescape(value)?;
            (key == name.as_bytes()).then_some(value)
        })
}

/// Go's `url.QueryUnescape`; `None` for a `%` not followed by two hex digits.
fn query_unescape(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = bytes.get(i + 1..i + 3)?;
                let hi = char::from(hex[0]).to_digit(16)?;
                let lo = char::from(hex[1]).to_digit(16)?;
                out.push(u8::try_from(hi * 16 + lo).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    Some(out)
}

/// A handshake `coder/websocket` refuses.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub(crate) status: u16,
    pub(crate) text: String,
    /// Go also sets `Sec-WebSocket-Version: 13`.
    pub(crate) version: bool,
}

impl Refusal {
    fn new(status: u16, text: String) -> Self {
        Self {
            status,
            text,
            version: false,
        }
    }
}

/// `coder/websocket`'s `verifyClientRequest`, for a request that `isWebSocket` already
/// accepted (so its `Connection` and `Upgrade` checks always pass).
pub(crate) fn verify_client_request(
    method: &str,
    http10: bool,
    headers: &Headers,
) -> Result<(), Refusal> {
    if http10 {
        return Err(Refusal::new(
            426,
            format!(
                "WebSocket protocol violation: handshake request must be at least HTTP/1.1: {}",
                go_quote_bytes(b"HTTP/1.0")
            ),
        ));
    }
    if method != "GET" {
        return Err(Refusal::new(
            405,
            format!(
                "WebSocket protocol violation: handshake request method is not GET but {}",
                go_quote_bytes(method.as_bytes())
            ),
        ));
    }
    let version = headers.get("sec-websocket-version");
    if version != b"13" {
        return Err(Refusal {
            status: 400,
            text: format!(
                "unsupported WebSocket protocol version (only 13 is supported): {}",
                go_quote_bytes(version)
            ),
            version: true,
        });
    }
    let mut keys = headers.values("sec-websocket-key");
    let Some(key) = keys.next() else {
        return Err(Refusal::new(
            400,
            "WebSocket protocol violation: missing Sec-WebSocket-Key".to_owned(),
        ));
    };
    if keys.next().is_some() {
        return Err(Refusal::new(
            400,
            "WebSocket protocol violation: multiple Sec-WebSocket-Key headers".to_owned(),
        ));
    }
    let key = go_trim_space(key);
    if !is_sixteen_byte_base64(key) {
        return Err(Refusal::new(
            400,
            format!(
                "WebSocket protocol violation: invalid Sec-WebSocket-Key {}, must be a 16 byte base64 encoded string",
                go_quote_bytes(key)
            ),
        ));
    }
    Ok(())
}

/// Whether Go's `base64.StdEncoding` decodes `key` to 16 bytes: 22 alphabet characters
/// and `==` (the decoder is not strict, so the unused bits may be set).
fn is_sixteen_byte_base64(key: &[u8]) -> bool {
    key.len() == 24
        && key[22..] == *b"=="
        && key[..22]
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

/// Go's `%q` of bytes: `strconv.Quote`, with each byte that isn't UTF-8 as `\xNN`.
pub(crate) fn go_quote_bytes(bytes: &[u8]) -> String {
    let mut out = String::from('"');
    for chunk in bytes.utf8_chunks() {
        let quoted = orchestra_platform::go_quote(chunk.valid());
        out.push_str(&quoted[1..quoted.len() - 1]);
        for b in chunk.invalid() {
            let _ = write!(out, "\\x{b:02x}");
        }
    }
    out.push('"');
    out
}

/// `coder/websocket`'s `selectSubprotocol` for `["orchestra"]`: the first offered
/// token equal to it under Unicode case folding, as the client wrote it.
pub(crate) fn select_subprotocol(headers: &Headers) -> Option<String> {
    headers
        .values("sec-websocket-protocol")
        .flat_map(|value| go_trim_space(value).split(|&b| b == b','))
        .map(go_trim_space)
        .find(|token| equal_fold(token, "orchestra"))
        .and_then(|token| String::from_utf8(token.to_vec()).ok())
}

/// axum's upgrade for a request that passed Go's checks, built from the headers it
/// reads; `None` when the connection can't be upgraded (no hyper upgrade, as in a test
/// that calls [`App::handle`] directly).
async fn websocket_upgrade(
    headers: &Headers,
    extensions: http::Extensions,
) -> Option<WebSocketUpgrade> {
    let key = HeaderValue::from_bytes(headers.get("sec-websocket-key")).ok()?;
    let (mut parts, ()) = http::Request::builder()
        .method(http::Method::GET)
        .version(http::Version::HTTP_11)
        .header(header::CONNECTION, "upgrade")
        .header(header::UPGRADE, "websocket")
        .header(header::SEC_WEBSOCKET_VERSION, "13")
        .header(header::SEC_WEBSOCKET_KEY, key)
        .body(())
        .ok()?
        .into_parts();
    parts.extensions = extensions;
    WebSocketUpgrade::from_request_parts(&mut parts, &())
        .await
        .ok()
}

/// What woke the stream.
enum Event {
    /// A client message, an error, or `None` when the connection is gone.
    Client(Option<Result<Message, axum::Error>>),
    Record(Result<Arc<Record>, NextError>),
}

/// The loop of Go's `events` after `Accept`, with its read goroutine folded in.
async fn stream(mut socket: WebSocket, mut sub: Subscription, _open: StreamGuard) {
    let mut client_first = true;
    loop {
        let event = next_event(&mut socket, &mut sub, client_first).await;
        // Take turns, so neither a busy client nor a long replay starves the other.
        client_first = !client_first;
        match event {
            Event::Record(Ok(rec)) => {
                let payload = Arc::unwrap_or_clone(rec).payload;
                if socket.send(Message::Text(payload.into())).await.is_err() {
                    return;
                }
            }
            Event::Record(Err(NextError::Slow)) => {
                close(&mut socket, TRY_AGAIN_LATER, RECONNECT).await;
                return;
            }
            // Go returns without a close frame.
            Event::Record(Err(NextError::Store(_))) | Event::Client(None) => return,
            Event::Client(Some(Ok(Message::Close(_)))) => {
                // The echo is queued; the next read sends it, then ends.
                let _ = tokio::time::timeout(CLOSE_WAIT, socket.recv()).await;
                return;
            }
            Event::Client(Some(Ok(Message::Ping(payload)))) => {
                // tungstenite has queued the pong; sending it here (it replaces the queued
                // one) waits until it is written, so no other message is read meanwhile.
                // Go gives the pong 5 s, then closes the connection without a close frame.
                let pong = socket.send(Message::Pong(payload));
                if !matches!(tokio::time::timeout(CONTROL_WAIT, pong).await, Ok(Ok(()))) {
                    return;
                }
            }
            Event::Client(Some(Ok(_))) => {}
            Event::Client(Some(Err(err))) => {
                if message_too_long(&err) {
                    let reason = format!("read limited at {} bytes", READ_LIMIT + 1);
                    close(&mut socket, MESSAGE_TOO_BIG, &reason).await;
                }
                return;
            }
        }
    }
}

/// The next client message or record, whichever is ready first.
async fn next_event(socket: &mut WebSocket, sub: &mut Subscription, client_first: bool) -> Event {
    let mut client = pin!(socket.recv());
    let mut record = pin!(sub.next());
    poll_fn(|cx| {
        for client_turn in [client_first, !client_first] {
            if client_turn {
                if let Poll::Ready(msg) = client.as_mut().poll(cx) {
                    return Poll::Ready(Event::Client(msg));
                }
            } else if let Poll::Ready(rec) = record.as_mut().poll(cx) {
                return Poll::Ready(Event::Record(rec));
            }
        }
        Poll::Pending
    })
    .await
}

/// tungstenite's "message too long" (over [`READ_LIMIT`], in one frame or several),
/// which Go answers with 1009. axum wraps tungstenite's error, whose type this crate
/// can't name, so its text says it: a tungstenite update that rewords it fails the test
/// `oversized_message_is_closed_with_1009`.
fn message_too_long(err: &axum::Error) -> bool {
    err.to_string()
        .starts_with("Space limit exceeded: Message too long")
}

/// `coder/websocket`'s `Close`: sends the close frame, waits up to 5 s for the peer's,
/// then the connection is dropped.
async fn close(socket: &mut WebSocket, code: u16, reason: &str) {
    let frame = Message::Close(Some(CloseFrame {
        code,
        reason: reason.into(),
    }));
    if !matches!(
        tokio::time::timeout(CLOSE_WAIT, socket.send(frame)).await,
        Ok(Ok(()))
    ) {
        return;
    }
    let _ = tokio::time::timeout(CLOSE_WAIT, async {
        while let Some(Ok(msg)) = socket.recv().await {
            if matches!(msg, Message::Close(_)) {
                break;
            }
        }
    })
    .await;
}

#[cfg(test)]
#[path = "events_tests.rs"]
mod tests;
