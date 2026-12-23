//! The events stream, from Go's `internal/app/live_test.go` (over real sockets) and
//! the handshake rules of `coder/websocket` that Go's handler relies on.

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::*;
use crate::app::server::{Running, Timeouts, reserve_listener, start, start_with};
use crate::app::test_dir::{TestDir, add_session};
use crate::app::{AppConfig, Headers};
use crate::store::Store;

/// Made up for the tests; not a real secret.
const TOKEN: &str = "events-test-token-0123456789abcdef";

/// RFC 6455's sample key; its accept value is `s3pPLMBiTxaQ9kYGzzhZRbK+xOo=`.
const KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";

// ---------------------------------------------------------------------------------
// The handshake rules, without sockets.

fn headers(list: &[(&str, &[u8])]) -> Headers {
    let mut h = Headers::default();
    for (name, value) in list {
        h.add(name, value.to_vec());
    }
    h
}

/// Go's `r.URL.Query()["after"][0]` and `strconv.ParseInt`, measured against Go 1.27
/// by `tests/parity` (`TestAppEventsHandshakeMatches`).
#[test]
fn after_is_the_first_query_value_parsed_as_go_does() {
    let cases: &[(&str, Option<i64>)] = &[
        ("", Some(0)),
        ("other=1", Some(0)),
        ("after=2", Some(2)),
        ("after=-1", Some(-1)), // a number; the offset check refuses it later
        ("after=+1", None),     // `+` is a space
        ("after=%2B1", Some(1)),
        ("after=", None),
        ("after", None),
        ("after=x", None),
        ("after=1.0", None),
        ("after=1_0", None),
        ("after=%201", None),
        ("after=9223372036854775807", Some(i64::MAX)),
        ("after=9223372036854775808", None),
        ("after=1&after=x", Some(1)),
        ("after=x&after=1", None),
        ("after=x;y&after=1", Some(1)), // a pair with `;` is skipped
        ("after=%zz&after=3", Some(3)), // so is a bad escape
        ("a%zz=1&after=3", Some(3)),
        ("&&after=4&", Some(4)),
        ("%61fter=5", Some(5)),
        ("after=%ff", None),
    ];
    for (query, want) in cases {
        assert_eq!(after_param(query), *want, "{query:?}");
    }
}

#[test]
fn handshake_checks_match_coder_websocket() {
    let good = |extra: &[(&str, &[u8])]| {
        let mut list: Vec<(&str, &[u8])> = vec![
            ("Sec-WebSocket-Version", b"13"),
            ("Sec-WebSocket-Key", KEY.as_bytes()),
        ];
        list.extend_from_slice(extra);
        headers(&list)
    };
    assert_eq!(verify_client_request("GET", false, &good(&[])), Ok(()));
    let refused = |method: &str, http10: bool, h: &Headers| {
        verify_client_request(method, http10, h).expect_err("accepted")
    };
    let r = refused("GET", true, &good(&[]));
    assert_eq!(
        (r.status, r.text.as_str()),
        (
            426,
            r#"WebSocket protocol violation: handshake request must be at least HTTP/1.1: "HTTP/1.0""#
        )
    );
    let r = refused("POST", false, &good(&[]));
    assert_eq!(
        (r.status, r.text.as_str(), r.version),
        (
            405,
            r#"WebSocket protocol violation: handshake request method is not GET but "POST""#,
            false
        )
    );
    assert_eq!(refused("HEAD", false, &good(&[])).status, 405);
    for version in [&b""[..], b"12", b" 13x"] {
        let h = headers(&[
            ("Sec-WebSocket-Version", version),
            ("Sec-WebSocket-Key", KEY.as_bytes()),
        ]);
        let r = refused("GET", false, &h);
        assert_eq!((r.status, r.version), (400, true));
        assert!(
            r.text
                .starts_with("unsupported WebSocket protocol version (only 13 is supported): \""),
            "{}",
            r.text
        );
    }
    let r = refused("GET", false, &headers(&[("Sec-WebSocket-Version", b"13")]));
    assert_eq!(
        r.text,
        "WebSocket protocol violation: missing Sec-WebSocket-Key"
    );
    let r = refused(
        "GET",
        false,
        &good(&[("Sec-WebSocket-Key", KEY.as_bytes())]),
    );
    assert_eq!(
        r.text,
        "WebSocket protocol violation: multiple Sec-WebSocket-Key headers"
    );
    let bad_key = |key: &[u8]| {
        let h = headers(&[("Sec-WebSocket-Version", b"13"), ("Sec-WebSocket-Key", key)]);
        refused("GET", false, &h).text
    };
    for (key, quoted) in [
        (&b"not base64!"[..], r#""not base64!""#),
        (b"AAECAwQFBgcICQoLDA0O", r#""AAECAwQFBgcICQoLDA0O""#),
        (b"AQIDBAUGBwgJCgsMDQ4PEA", r#""AQIDBAUGBwgJCgsMDQ4PEA""#),
        (b"AQIDBAUGBwgJCgsMDQ4PE===", r#""AQIDBAUGBwgJCgsMDQ4PE===""#),
        (b"a\"b\tc\\d", r#""a\"b\tc\\d""#),
        (b"k\xe9y\xff", r#""k\xe9y\xff""#),
        (b"", r#""""#),
    ] {
        assert_eq!(
            bad_key(key),
            format!(
                "WebSocket protocol violation: invalid Sec-WebSocket-Key {quoted}, must be a 16 byte base64 encoded string"
            )
        );
    }
    // Go trims Unicode spaces from the key; the decoder ignores unused bits.
    for key in ["\u{a0}AQIDBAUGBwgJCgsMDQ4PEA==", "AQIDBAUGBwgJCgsMDQ4PEB=="] {
        let h = headers(&[
            ("Sec-WebSocket-Version", b"13"),
            ("Sec-WebSocket-Key", key.as_bytes()),
        ]);
        assert_eq!(verify_client_request("GET", false, &h), Ok(()), "{key:?}");
    }
}

#[test]
fn subprotocol_is_the_first_orchestra_token_as_sent() {
    let select = |values: &[&str]| {
        let list: Vec<(&str, &[u8])> = values
            .iter()
            .map(|v| ("Sec-WebSocket-Protocol", v.as_bytes()))
            .collect();
        select_subprotocol(&headers(&list))
    };
    assert_eq!(
        select(&["orchestra, orchestra.token.x"]),
        Some("orchestra".into())
    );
    assert_eq!(
        select(&["orchestra.token.x, ORCHESTRA"]),
        Some("ORCHESTRA".into())
    );
    assert_eq!(select(&["a", " Orchestra ,b"]), Some("Orchestra".into()));
    assert_eq!(select(&["orcheſtra"]), Some("orcheſtra".into()));
    assert_eq!(select(&["orchestra.token.x"]), None);
    assert_eq!(select(&[]), None);
}

// ---------------------------------------------------------------------------------
// Over real sockets.

/// A running server with one session, and its data folder.
struct Served {
    running: Option<Running>,
    sid: String,
    data: PathBuf,
    _dir: TestDir,
}

impl Served {
    fn new(name: &str) -> Self {
        Self::with_timeouts(name, None)
    }

    fn with_timeouts(name: &str, timeouts: Option<Timeouts>) -> Self {
        let dir = TestDir::new(&format!("events-{name}"));
        let data = dir.path().join("data");
        let store = Store::open(&data).unwrap();
        let sid = add_session(&store, &dir.path().join("project"));
        store.close().unwrap();
        let mut served = Self {
            running: None,
            sid,
            data,
            _dir: dir,
        };
        served.start(timeouts);
        served
    }

    /// Starts (again) on the same data folder.
    fn start(&mut self, timeouts: Option<Timeouts>) {
        let listener = reserve_listener().unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = App::new(AppConfig {
            store: crate::store::tests::open_store(&self.data),
            port,
            token: TOKEN.to_owned(),
            player_health: None,
            models: None,
            key_present: None,
            folder_picker: None,
            web: None,
            log: None,
            factory: None,
        })
        .unwrap_or_else(|err| panic!("{err}"));
        let running = match timeouts {
            Some(timeouts) => start_with(listener, app, timeouts),
            None => start(listener, app),
        };
        self.running = Some(running.unwrap());
    }

    fn running(&self) -> &Running {
        self.running.as_ref().unwrap()
    }

    fn port(&self) -> u16 {
        self.running().port()
    }

    fn stop(&mut self) {
        self.running.take().unwrap().stop().unwrap();
    }

    fn publish(&self, text: &str) -> i64 {
        let event = BTreeMap::from([
            ("type".to_owned(), Value::String("text.delta".to_owned())),
            ("text".to_owned(), Value::String(text.to_owned())),
        ]);
        self.running().app().publish(&self.sid, &event).unwrap().seq
    }

    /// An upgrade request for `target` with the token subprotocol and `extra` lines.
    fn request(&self, target: &str, extra: &str) -> String {
        format!(
            "GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {KEY}\r\n{extra}\r\n",
            self.port()
        )
    }

    /// Waits until `count` streams of the session finished their replay (a stream
    /// still replaying reads new records from the journal, so it is never behind).
    fn wait_live(&self, count: usize) {
        let deadline = Instant::now() + Duration::from_secs(10);
        let hub = &self.running().app().inner.hub;
        while hub.live_subscribers(&self.sid) < count {
            assert!(Instant::now() < deadline, "no live stream after 10 s");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn events(&self, query: &str) -> String {
        format!("/api/sessions/{}/events{query}", self.sid)
    }

    /// Connects with the token subprotocol; panics unless the server answers 101.
    fn dial(&self, after: i64) -> Ws {
        let req = self.request(
            &self.events(&format!("?after={after}")),
            &format!("Sec-WebSocket-Protocol: orchestra, orchestra.token.{TOKEN}\r\n"),
        );
        let (head, ws) = handshake(self.port(), &req);
        assert!(
            head.starts_with("HTTP/1.1 101 Switching Protocols\r\n"),
            "{head}"
        );
        ws
    }
}

/// Sends `req` and reads the answer's head; the connection stays open.
fn handshake(port: u16, req: &str) -> (String, Ws) {
    let mut conn = TcpStream::connect(("127.0.0.1", port)).unwrap();
    // Only so that a hang fails: a busy machine may need long to replay a big journal.
    conn.set_read_timeout(Some(Duration::from_secs(60)))
        .unwrap();
    conn.write_all(req.as_bytes()).unwrap();
    let mut r = BufReader::new(conn);
    let mut head = String::new();
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).unwrap() == 0 {
            break;
        }
        head.push_str(&line);
        if line == "\r\n" {
            break;
        }
    }
    (head, Ws { r })
}

/// Sends a request and reads the whole answer (head and body).
fn refused(port: u16, req: &str) -> String {
    let req = req.replacen("\r\n", "\r\nConnection: close\r\n", 1);
    let (mut head, mut ws) = handshake(port, &req);
    let mut body = String::new();
    ws.r.read_to_string(&mut body).unwrap();
    head.push_str(&body);
    head
}

/// A minimal client side of RFC 6455, enough for the tests.
struct Ws {
    r: BufReader<TcpStream>,
}

#[derive(Debug, PartialEq, Eq)]
struct Frame {
    op: u8,
    payload: Vec<u8>,
}

impl Frame {
    fn close_code(&self) -> (u16, String) {
        assert_eq!(self.op, 8, "{self:?}");
        let code = u16::from_be_bytes([self.payload[0], self.payload[1]]);
        (
            code,
            String::from_utf8_lossy(&self.payload[2..]).into_owned(),
        )
    }

    fn text(&self) -> String {
        assert_eq!(self.op, 1, "{self:?}");
        String::from_utf8(self.payload.clone()).unwrap()
    }
}

impl Ws {
    fn read(&mut self) -> std::io::Result<Frame> {
        let mut head = [0u8; 2];
        self.r.read_exact(&mut head)?;
        assert_eq!(head[1] & 0x80, 0, "a server frame is never masked");
        let len = match head[1] & 0x7f {
            126 => {
                let mut b = [0u8; 2];
                self.r.read_exact(&mut b)?;
                u64::from(u16::from_be_bytes(b))
            }
            127 => {
                let mut b = [0u8; 8];
                self.r.read_exact(&mut b)?;
                u64::from_be_bytes(b)
            }
            n => u64::from(n),
        };
        let mut payload = vec![0u8; usize::try_from(len).unwrap()];
        self.r.read_exact(&mut payload)?;
        assert_eq!(head[0] & 0x80, 0x80, "a server frame is never fragmented");
        Ok(Frame {
            op: head[0] & 0x0f,
            payload,
        })
    }

    /// The seq of the next text message.
    fn seq(&mut self) -> i64 {
        let text = self.read().unwrap().text();
        let start = text.find("\"seq\": ").unwrap() + 7;
        let end = text[start..].find(',').unwrap() + start;
        text[start..end].parse().unwrap()
    }

    fn write(&mut self, first: u8, payload: &[u8]) {
        self.r.get_mut().write_all(&frame(first, payload)).unwrap();
    }

    fn close(&mut self, code: u16, reason: &str) {
        let mut payload = code.to_be_bytes().to_vec();
        payload.extend_from_slice(reason.as_bytes());
        self.write(0x88, &payload);
    }

    /// Whether the server ended the TCP connection (EOF or reset).
    fn ended(&mut self) -> bool {
        let mut b = [0u8; 1];
        matches!(self.r.read(&mut b), Ok(0) | Err(_))
    }
}

/// One masked client frame; `first` is its first byte (FIN, RSV and opcode).
fn frame(first: u8, payload: &[u8]) -> Vec<u8> {
    let mask = [0x37, 0xfa, 0x21, 0x3d];
    let mut out = vec![first];
    match payload.len() {
        n if n < 126 => out.push(0x80 | u8::try_from(n).unwrap()),
        n if n < 65536 => {
            out.push(0x80 | 0x7e);
            out.extend_from_slice(&u16::try_from(n).unwrap().to_be_bytes());
        }
        n => {
            out.push(0x80 | 0x7f);
            out.extend_from_slice(&u64::try_from(n).unwrap().to_be_bytes());
        }
    }
    out.extend_from_slice(&mask);
    out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    out
}

/// The subprotocol line that carries the test token.
fn with_token() -> String {
    format!("Sec-WebSocket-Protocol: orchestra, orchestra.token.{TOKEN}\r\n")
}

/// Go: `TestLiveWebSocketBoundary`, the refusals: no or a wrong token, a foreign
/// origin, a token in the query, and a bad offset or session, each a 403.
#[test]
fn websocket_boundary_refusals() {
    let s = Served::new("boundary");
    s.publish("one");
    let port = s.port();
    let base = s.events("");
    let with_token = with_token();
    let cases = [
        (
            "no token",
            s.request(&base, "Sec-WebSocket-Protocol: orchestra\r\n"),
        ),
        (
            "wrong token",
            s.request(
                &base,
                "Sec-WebSocket-Protocol: orchestra, orchestra.token.wrong-token-wrong-token-xx\r\n",
            ),
        ),
        (
            "foreign origin",
            s.request(&base, &format!("{with_token}Origin: https://evil.test\r\n")),
        ),
        (
            "query token",
            s.request(&format!("{base}?token={TOKEN}"), ""),
        ),
        (
            "token without the orchestra subprotocol",
            s.request(
                &base,
                &format!("Sec-WebSocket-Protocol: orchestra.token.{TOKEN}\r\n"),
            ),
        ),
        (
            "offset too large",
            s.request(&s.events("?after=5"), &with_token),
        ),
        ("bad offset", s.request(&s.events("?after=x"), &with_token)),
        (
            "unknown session",
            s.request("/api/sessions/missing/events", &with_token),
        ),
    ];
    for (name, req) in cases {
        let reply = refused(port, &req);
        assert!(
            reply.starts_with("HTTP/1.1 403 Forbidden\r\n"),
            "{name}: {reply}"
        );
        assert!(!reply.contains(TOKEN), "{name}");
    }
}

/// Go: `TestLiveWebSocketBoundary`, the accepted handshakes.
#[test]
fn websocket_boundary_accepts() {
    let s = Served::new("boundary-ok");
    let port = s.port();
    let base = s.events("");
    let with_token = with_token();
    // A native client may use the Bearer header instead of the subprotocol.
    let (head, _ws) = handshake(
        port,
        &s.request(&base, &format!("Authorization: Bearer {TOKEN}\r\n")),
    );
    assert!(head.starts_with("HTTP/1.1 101 "), "{head}");
    assert!(
        !head.to_ascii_lowercase().contains("sec-websocket-protocol"),
        "{head}"
    );
    // With the subprotocol: Go's answer, without compression.
    let req = s.request(
        &base,
        &format!("{with_token}Sec-WebSocket-Extensions: permessage-deflate\r\n"),
    );
    let (head, _ws) = handshake(port, &req);
    let lower = head.to_ascii_lowercase();
    for line in [
        "upgrade: websocket\r\n",
        "connection: upgrade\r\n",
        "sec-websocket-accept: s3pplmbitxaq9kygzzhzrbk+xoo=\r\n",
        "sec-websocket-protocol: orchestra\r\n",
        "cache-control: no-store\r\n",
        "x-content-type-options: nosniff\r\n",
    ] {
        assert!(lower.contains(line), "{line}: {head}");
    }
    assert!(!lower.contains("sec-websocket-extensions"), "{head}");
    assert!(!lower.contains("content-length"), "{head}");
    assert!(!head.contains(TOKEN));
}

/// Go: `TestLiveWebSocketBoundary`, the checks after the session check: plain HTTP finds
/// no route, then `coder/websocket`'s own refusals.
#[test]
fn websocket_boundary_protocol_checks() {
    let s = Served::new("boundary-http");
    let port = s.port();
    let base = s.events("");
    let with_token = with_token();
    // Plain HTTP on the events route finds no route.
    let reply = refused(
        port,
        &format!(
            "GET {base} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"
        ),
    );
    assert!(reply.starts_with("HTTP/1.1 404 Not Found\r\n"), "{reply}");
    // coder/websocket's own checks, after the session check.
    let post_request = s
        .request(&base, &with_token)
        .replacen("GET", "POST", 1)
        .replacen("\r\n\r\n", "\r\nContent-Length: 0\r\n\r\n", 1);
    let reply = refused(port, &post_request);
    assert!(reply.starts_with("HTTP/1.1 405 "), "{reply}");
    assert!(
        reply.ends_with(
            "\r\n\r\nWebSocket protocol violation: handshake request method is not GET but \"POST\"\n"
        ),
        "{reply}"
    );
    let old = s
        .request(&base, &with_token)
        .replacen("HTTP/1.1", "HTTP/1.0", 1);
    let reply = refused(port, &old);
    // Go, like hyper, answers an HTTP/1.0 request with an HTTP/1.0 status line.
    assert!(reply.starts_with("HTTP/1.0 426 "), "{reply}");
    let no_version = s
        .request(&base, &with_token)
        .replacen("Sec-WebSocket-Version: 13\r\n", "", 1);
    let reply = refused(port, &no_version);
    assert!(reply.starts_with("HTTP/1.1 400 "), "{reply}");
    assert!(
        reply
            .to_ascii_lowercase()
            .contains("sec-websocket-version: 13\r\n")
    );
}

/// Replay after a seq, then live records; a client close is echoed (Go: the parts of
/// `TestLiveDisconnectReplayRestartAndFollowupOverRealSockets` without players).
#[test]
fn replay_then_live_and_client_close_is_echoed() {
    let s = Served::new("replay");
    for text in ["a", "b", "c"] {
        s.publish(text);
    }
    let mut ws = s.dial(1);
    assert_eq!((ws.seq(), ws.seq()), (2, 3));
    assert_eq!(s.publish("live"), 4);
    assert_eq!(ws.seq(), 4);
    // A ping is answered; text and binary are ignored.
    ws.write(0x89, b"hi");
    assert_eq!(
        ws.read().unwrap(),
        Frame {
            op: 10,
            payload: b"hi".to_vec()
        }
    );
    ws.write(0x81, b"ignored");
    ws.write(0x82, b"ignored");
    s.publish("after");
    assert_eq!(ws.seq(), 5);
    ws.close(1000, "bye");
    assert_eq!(ws.read().unwrap().close_code(), (1000, "bye".to_owned()));
    assert!(ws.ended());
}

/// Go: `TestLiveDisconnectReplayRestartAndFollowupOverRealSockets`, the socket parts:
/// a client that went away replays what it missed, also after a restart.
#[test]
fn disconnect_replay_and_restart() {
    let mut s = Served::new("restart");
    let mut ws = s.dial(0);
    let first = s.publish("first");
    assert_eq!(ws.seq(), first);
    drop(ws); // the UI disconnects
    s.publish("second");
    s.publish("last");
    let mut ws = s.dial(first);
    assert_eq!((ws.seq(), ws.seq()), (2, 3));
    drop(ws);
    s.stop();
    s.start(None);
    let mut ws = s.dial(3);
    assert_eq!(s.publish("follow up"), 4);
    assert_eq!(ws.seq(), 4);
}

/// Go: `TestLiveShutdownClosesSubscribersWithTryAgainLater`.
#[test]
fn shutdown_closes_subscribers_with_try_again_later() {
    let mut s = Served::new("shutdown");
    s.publish("one");
    let mut ws = s.dial(0);
    assert_eq!(ws.seq(), 1);
    let running = s.running.take().unwrap();
    let app = running.app().clone();
    let started = Instant::now();
    let stopper = std::thread::spawn(move || running.stop());
    let frame = ws.read().unwrap();
    assert_eq!(
        frame.close_code(),
        (1013, "Reconnect with last received seq".to_owned())
    );
    ws.close(1013, "");
    assert!(ws.ended());
    stopper.join().unwrap().unwrap();
    // The stream ended, so shutdown didn't wait the full 10 s.
    assert!(started.elapsed() < Duration::from_secs(8));
    // The store is closed: publishing fails.
    assert!(app.publish(&s.sid, &BTreeMap::new()).is_err());
    // A new stream is refused once closed.
    assert!(app.inner.streams.open().is_none());
}

/// An upgraded connection has no read deadline (the server clears the deadlines as Go
/// does on hijack): past the header and idle timeouts, a quiet stream still delivers.
/// Both are shortened here; `server::tests::go_timeouts_are_gos_values` checks the real
/// ones, and the comparison suite waits past the real header timeout.
#[test]
fn idle_stream_outlives_the_idle_timeout() {
    let timeouts = Timeouts {
        header: Duration::from_millis(500),
        idle: Duration::from_secs(1),
    };
    let s = Served::with_timeouts("idle-short", Some(timeouts));
    // The shortened deadlines do apply to plain connections.
    let (head, mut plain) = handshake(s.port(), "GET /x HTTP/1.1\r\n");
    assert!(head.is_empty() || head.starts_with("HTTP/1.1 4"), "{head}");
    let _ = plain.ended();
    let mut ws = s.dial(0);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(s.publish("late"), 1);
    assert_eq!(ws.seq(), 1);
}

/// coder/websocket's read limit: a message over 32768 bytes is closed with 1009.
#[test]
fn oversized_message_is_closed_with_1009() {
    let s = Served::new("too-big");
    let mut ws = s.dial(0);
    ws.write(0x81, &vec![b'x'; READ_LIMIT]);
    s.publish("still open");
    assert_eq!(ws.seq(), 1);
    ws.write(0x81, &vec![b'x'; READ_LIMIT + 1]);
    assert_eq!(
        ws.read().unwrap().close_code(),
        (1009, "read limited at 32769 bytes".to_owned())
    );
    // The limit is on the message, not the frame.
    let mut ws = s.dial(1);
    ws.write(0x01, &vec![b'x'; READ_LIMIT / 2]);
    ws.write(0x80, &vec![b'x'; READ_LIMIT / 2]);
    s.publish("fragments at the limit");
    assert_eq!(ws.seq(), 2);
    ws.write(0x02, &vec![b'x'; READ_LIMIT / 2]);
    ws.write(0x80, &vec![b'x'; READ_LIMIT / 2 + 1]);
    assert_eq!(
        ws.read().unwrap().close_code(),
        (1009, "read limited at 32769 bytes".to_owned())
    );
}

/// A subscriber that doesn't read falls behind and is told to reconnect; the records
/// it got are contiguous, and a reconnect replays the rest.
#[test]
fn slow_subscriber_is_closed_and_can_replay() {
    let s = Served::new("slow");
    let mut ws = s.dial(0);
    s.wait_live(1);
    assert_eq!(s.publish("start"), 1);
    assert_eq!(ws.seq(), 1);
    // 32 MiB: more than the socket buffers between the two (Windows loopback ones too)
    // and the 128 queued records together.
    let big = "x".repeat(32 * 1024);
    let mut last = 0;
    for _ in 0..1000 {
        last = s.publish(&big);
    }
    let mut seen = 1;
    let code = loop {
        let frame = ws.read().unwrap();
        if frame.op == 8 {
            break frame.close_code();
        }
        seen += 1;
        let text = frame.text();
        assert!(text.contains(&format!("\"seq\": {seen},")), "out of order");
    };
    assert_eq!(code, (1013, "Reconnect with last received seq".to_owned()));
    assert!(seen < last, "the subscriber was never behind");
    let mut ws = s.dial(seen);
    for want in seen + 1..=last {
        assert_eq!(ws.seq(), want);
    }
}

/// A client that never pauses its pings during a long replay still gets every record in
/// order, and each journal page is read once (security review of PR 3B: a cancelled
/// read used to be thrown away and started again, holding the store's lock each time).
#[test]
fn pings_during_a_long_replay_neither_stop_nor_repeat_it() {
    let s = Served::new("ping-replay");
    for i in 0..1500 {
        s.publish(&i.to_string());
    }
    let mut ws = s.dial(0);
    let mut writer = ws.r.get_ref().try_clone().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let pinger = {
        let stop = Arc::clone(&stop);
        let ping = frame(0x89, b"busy");
        std::thread::spawn(move || {
            let mut sent = 0u64;
            while !stop.load(Ordering::SeqCst) && writer.write_all(&ping).is_ok() {
                sent += 1;
            }
            sent
        })
    };
    let (mut want, mut pongs) = (1, 0);
    let deadline = Instant::now() + Duration::from_secs(60);
    while want <= 1500 {
        // Pongs keep coming, so a stalled replay shows only here.
        assert!(
            Instant::now() < deadline,
            "the replay stalled before seq {want}"
        );
        let frame = ws.read().unwrap();
        if frame.op == 10 {
            pongs += 1;
            continue;
        }
        let text = frame.text();
        assert!(
            text.contains(&format!("\"seq\": {want},")),
            "want {want}: {text}"
        );
        want += 1;
    }
    s.wait_live(1);
    stop.store(true, Ordering::SeqCst);
    let sent = pinger.join().unwrap();
    assert!(
        pongs > 0 && sent > 0,
        "the client never pinged during the replay"
    );
    // Pages after 0 (1000 records), after 1000 (500) and after 1500 (none).
    assert_eq!(s.running().app().inner.hub.page_reads(), 3);
}

/// The most a client may write in pings that are never answered (its reads stop)
/// before the server must stop reading. The socket buffers between the two hold much
/// less.
const PING_FLOOD_LIMIT: usize = 64 << 20;

/// A client that sends pings and never reads: as in Go, the server stops reading once a
/// pong can't be written, gives the pong 5 s, then drops the connection without a close
/// frame. Its memory stays bounded (tungstenite would otherwise queue every pong).
#[test]
fn a_client_that_pings_but_never_reads_is_dropped() {
    let s = Served::new("ping-flood");
    let mut ws = s.dial(0);
    s.wait_live(1);
    let conn = ws.r.get_mut();
    conn.set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let batch = frame(0x89, &[b'p'; 125]).repeat(64);
    let mut written = 0;
    let blocked = loop {
        match conn.write(&batch) {
            Ok(n) if written + n <= PING_FLOOD_LIMIT => written += n,
            Ok(_) => break false,
            // A signal cut the call short: nothing was written, so try again.
            Err(err) if err.kind() == ErrorKind::Interrupted => {}
            Err(err) => {
                // Blocked, or already dropped: filling large socket buffers (Linux
                // autotunes them) can take longer than the server's 5 s pong limit, so
                // the server may close before the client's write ever blocks.
                assert!(
                    matches!(
                        err.kind(),
                        ErrorKind::WouldBlock
                            | ErrorKind::TimedOut
                            | ErrorKind::ConnectionReset
                            | ErrorKind::ConnectionAborted
                            | ErrorKind::BrokenPipe
                    ),
                    "{err}"
                );
                break true;
            }
        }
    };
    assert!(
        blocked,
        "the server read {written} bytes of pings it couldn't answer"
    );
    eprintln!("ping flood: the client wrote {written} bytes before the server stopped reading");
    // Past Go's 5 s for the pong, the server has dropped the connection: only pongs
    // are left to read, then the end.
    std::thread::sleep(CONTROL_WAIT + Duration::from_secs(2));
    loop {
        match ws.read() {
            Ok(frame) => assert_eq!(frame.op, 10, "{frame:?}"),
            Err(err) => {
                assert!(
                    !matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
                    "the connection is still open: {err}"
                );
                break;
            }
        }
    }
}
