//! The server over real sockets, from Go's `internal/app/live_test.go`.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Instant as StdInstant;

use super::*;
use crate::app::test_dir::TestDir;
use crate::app::{App, AppConfig};
use crate::store::Store;

/// Made up for the tests; not a real secret.
const TOKEN: &str = "server-test-token-0123456789abcdef";

/// A running server and its data folder. Fields drop in order: the server (and its
/// store) first, then the folder.
struct Served {
    running: Running,
    _dir: TestDir,
}

fn start_app(name: &str) -> Served {
    let dir = TestDir::new(&format!("server-{name}"));
    let root = dir.path();
    let listener = reserve_listener().unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = App::new(AppConfig {
        store: Store::open(&root.join("data")).unwrap(),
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
    Served {
        running: start(listener, app).unwrap(),
        _dir: dir,
    }
}

fn exchange(port: u16, raw: &str) -> String {
    let mut conn = TcpStream::connect(("127.0.0.1", port)).unwrap();
    conn.write_all(raw.as_bytes()).unwrap();
    let mut out = String::new();
    conn.read_to_string(&mut out).unwrap();
    out
}

/// Go: TestLauncherSocketIsRandomPortAndIPv4Loopback.
#[test]
fn socket_is_random_port_and_ipv4_loopback() {
    let listener = reserve_listener().unwrap();
    let addr = listener.local_addr().unwrap();
    assert_eq!(addr.ip().to_string(), "127.0.0.1");
    assert_ne!(addr.port(), 0);
}

/// Go: TestLauncherServePrintsURLAndTokenAndServesAPIOnly (serving over HTTP).
#[test]
fn serves_requests_over_http_and_stops() {
    let Served { running, _dir } = start_app("http");
    let port = running.port();
    let reply = exchange(
        port,
        &format!(
            "GET /api/capabilities HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {TOKEN}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(reply.starts_with("HTTP/1.1 200 OK\r\n"), "{reply}");
    assert!(
        reply.ends_with("\r\n\r\n{\"native_folder_picker\":false}"),
        "{reply}"
    );
    let reply = exchange(
        port,
        &format!(
            "GET /api/capabilities HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(
        reply.starts_with("HTTP/1.1 401 Unauthorized\r\n"),
        "{reply}"
    );
    running.stop().unwrap();
    // On Linux and macOS a program that another test is just starting still holds a copy of the
    // port for a moment, until it runs. Seen 9 times in 1262 stops with 4 threads starting
    // programs, and never in 3994 without.
    let until = StdInstant::now() + Duration::from_secs(5);
    while TcpStream::connect(("127.0.0.1", port)).is_ok() {
        assert!(StdInstant::now() < until, "the port is still open");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Go's `ReadHeaderTimeout`: a client that never finishes its request head is cut off
/// after 10 s, without a reply (also compared with Go in `tests/parity`).
#[test]
fn slow_request_head_is_closed_after_ten_seconds() {
    let Served { running, _dir } = start_app("slow");
    let mut conn = TcpStream::connect(("127.0.0.1", running.port())).unwrap();
    // A server without the timeout must fail this test, not hang it.
    conn.set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    conn.write_all(b"GET / HTTP/1.1\r\nHost: x").unwrap();
    let started = StdInstant::now();
    let mut out = Vec::new();
    let _ = conn.read_to_end(&mut out);
    let waited = started.elapsed();
    assert!(out.is_empty(), "{}", String::from_utf8_lossy(&out));
    assert!(
        waited >= Duration::from_secs(9) && waited < Duration::from_secs(18),
        "{waited:?}"
    );
    running.stop().unwrap();
}

/// Dropping or stopping a server from inside a tokio runtime must not panic (it can't
/// block there, so the runtime ends in the background).
#[test]
fn dropping_inside_a_runtime_does_not_panic() {
    let outer = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let first = start_app("drop-in-runtime");
    let second = start_app("stop-in-runtime");
    outer.block_on(async move {
        drop(first);
        second.running.stop().unwrap();
    });
}

/// The server's read deadlines are Go's `http.Server` settings in
/// `internal/app/launcher.go`: `ReadHeaderTimeout` (`readHeaderLimit`, 10 s) and
/// `IdleTimeout` (2 min). Tests that wait past them use shorter [`Timeouts`]; the
/// comparison suite (`TestAppEventsStayOpenWhenIdle`) waits past the real ones.
#[test]
fn go_timeouts_are_gos_values() {
    assert_eq!(GO_TIMEOUTS.header, Duration::from_secs(10));
    assert_eq!(GO_TIMEOUTS.idle, Duration::from_secs(120));
}
