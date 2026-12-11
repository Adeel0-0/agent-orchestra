//! Go: `internal/openrouter/client_test.go`, run against the real transport. Go's tests
//! start an `httptest` server; here a small HTTP/1.1 server on 127.0.0.1 answers the
//! same way (Go: `newFakeServer`), so the requests cross a real socket. TLS itself is
//! not tested here: it needs a certificate the platform verifier trusts.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::proxy::ProxyEnv;
use super::*;
use crate::openrouter::client::{Client, ClientError};
use crate::openrouter::json::Object;
use crate::tools::Arg;

const CATALOG: &str = r#"{"data": [{"id": "test/tools", "supported_parameters": ["tools"], "context_length": 8192},
				{"id": "test/plain", "supported_parameters": []}]}"#;
const PONG: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"pong\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

/// One request as the server saw it.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Arg,
}

impl Seen {
    /// The value at `path` in the JSON body.
    fn field(&self, path: &[&str]) -> Option<&Arg> {
        let mut at = &self.body;
        for key in path {
            let Arg::Object(m) = at else { return None };
            at = m.get(*key)?;
        }
        Some(at)
    }

    fn model(&self) -> &str {
        match self.field(&["model"]) {
            Some(Arg::String(m)) => m,
            _ => "",
        }
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Default)]
struct Shared {
    seen: Mutex<Vec<Seen>>,
    redirect_to: Mutex<String>,
    stop: AtomicBool,
}

/// Go: `fakeServer`.
struct FakeServer {
    addr: String,
    shared: Arc<Shared>,
    release: Context,
}

impl FakeServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        let shared = Arc::new(Shared::default());
        *shared.redirect_to.lock().unwrap() = "/elsewhere".to_owned();
        let release = Context::new();
        let (s, r) = (Arc::clone(&shared), release.clone());
        thread::spawn(move || {
            for stream in listener.incoming() {
                if s.stop.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(stream) = stream else { continue };
                let (s, r) = (Arc::clone(&s), r.clone());
                thread::spawn(move || serve(stream, &s, &r));
            }
        });
        Self {
            addr,
            shared,
            release,
        }
    }

    fn api(&self) -> String {
        format!("{}/api/v1", self.addr)
    }

    fn seen(&self) -> Vec<Seen> {
        self.shared.seen.lock().unwrap().clone()
    }

    fn posts(&self) -> Vec<Seen> {
        self.seen()
            .into_iter()
            .filter(|s| s.method == "POST")
            .collect()
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.release.cancel();
        self.shared.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr.trim_start_matches("http://"));
    }
}

fn read_request(stream: &TcpStream) -> Option<Seen> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let mut seen = Seen {
        method: parts.next()?.to_owned(),
        path: parts.next()?.to_owned(),
        headers: Vec::new(),
        body: Arg::Null,
    };
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).ok()?;
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        let (k, v) = header.split_once(':')?;
        seen.headers
            .push((k.trim().to_owned(), v.trim().to_owned()));
    }
    let length: usize = seen
        .header("Content-Length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    seen.body = crate::tools::decode(&body).unwrap_or(Arg::Null);
    Some(seen)
}

fn head(status: &str, extra: &str) -> String {
    format!("HTTP/1.1 {status}\r\n{extra}Connection: close\r\n\r\n")
}

/// Go: the fake server's handler, plus a redirect and a slow-headers model.
fn serve(mut stream: TcpStream, shared: &Shared, release: &Context) {
    let Some(seen) = read_request(&stream) else {
        return;
    };
    shared.seen.lock().unwrap().push(seen.clone());
    let wait = || release.wait_timeout(Duration::from_secs(5));
    let mut write = |text: &str| {
        let _ = stream.write_all(text.as_bytes());
        let _ = stream.flush();
    };
    if seen.method == "GET" {
        match seen.path.as_str() {
            "/redirect/api/v1/models" => {
                let to = shared.redirect_to.lock().unwrap().clone();
                write(&head(
                    "302 Found",
                    &format!("Location: {to}\r\nContent-Length: 0\r\n"),
                ));
            }
            "/noloc/api/v1/models" => {
                let body = r#"{"error":{"message":"moved without a Location"}}"#;
                write(&head(
                    "302 Found",
                    &format!("Content-Length: {}\r\n", body.len()),
                ));
                write(body);
            }
            path => {
                write(&head("200 OK", ""));
                if path.starts_with("/hang/") {
                    wait();
                }
                write(CATALOG);
            }
        }
        return;
    }
    let model = seen.model().to_owned();
    let retries = shared
        .seen
        .lock()
        .unwrap()
        .iter()
        .filter(|s| s.model() == "test/retry")
        .count();
    match model.as_str() {
        "test/http-error" | "test/retry-wait" | "test/retry"
            if model != "test/retry" || retries == 1 =>
        {
            let (status, after) = match model.as_str() {
                "test/http-error" => ("400 Bad Request", "0"),
                "test/retry-wait" => ("429 Too Many Requests", "10"),
                _ => ("429 Too Many Requests", "0"),
            };
            let body = r#"{"error":{"message":"Unsupported parameter for test-key"}}"#;
            write(&head(
                status,
                &format!("Retry-After: {after}\r\nContent-Length: {}\r\n", body.len()),
            ));
            write(body);
            return;
        }
        "test/redirect" => {
            let to = shared.redirect_to.lock().unwrap().clone();
            write(&head(
                "307 Temporary Redirect",
                &format!("Location: {to}\r\nContent-Length: 0\r\n"),
            ));
            return;
        }
        "test/trickle-head" => {
            write("HTTP/1.1 200 OK\r\n");
            for _ in 0..20 {
                if release.wait_timeout(Duration::from_millis(100)) {
                    return;
                }
                write("X-Wait: 1\r\n");
            }
            write("Connection: close\r\n\r\n");
            write(PONG);
            return;
        }
        "test/slow-head" => {
            wait();
            write(&head("200 OK", ""));
            write(PONG);
            return;
        }
        _ => {}
    }
    write(&head("200 OK", "Content-Type: text/event-stream\r\n"));
    match model.as_str() {
        "test/partial-error" => {
            write(
                "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"},\"finish_reason\":null}]}\n\ndata: {\"error\":{\"code\":503,\"message\":\"unavailable\"}}\n\n",
            );
            return;
        }
        "test/hang" => {
            write(
                "data: {\"choices\":[{\"delta\":{\"content\":\"waiting\"},\"finish_reason\":null}]}\n\n",
            );
            wait();
        }
        _ => {}
    }
    write(PONG);
}

/// A transport that ignores the environment's proxy settings.
fn transport(timeout: Duration) -> Arc<HttpsTransport> {
    Arc::new(HttpsTransport::build(
        timeout,
        ProxyEnv::from_lookup(|_| None),
    ))
}

fn client(base: &str, key: &str) -> Client {
    let mut c = Client::with_key(transport(TIMEOUT), key);
    c.base_url = base.to_owned();
    c
}

fn body(model: &str) -> Object {
    Object::from([
        ("model".to_owned(), Arg::String(model.to_owned())),
        ("messages".to_owned(), Arg::Array(vec![])),
    ])
}

fn collect(ctx: &Context, c: &Client, body: &Object) -> Result<Vec<Object>, ClientError> {
    let mut chunks = Vec::new();
    c.stream(ctx, body, &mut |m| {
        chunks.push(m);
        Ok(())
    })?;
    Ok(chunks)
}

fn content_of(chunk: &Object) -> Option<String> {
    let Some(Arg::Array(choices)) = chunk.get("choices") else {
        return None;
    };
    let Some(Arg::Object(choice)) = choices.first() else {
        return None;
    };
    let Some(Arg::Object(delta)) = choice.get("delta") else {
        return None;
    };
    match delta.get("content") {
        Some(Arg::String(text)) => Some(text.clone()),
        _ => None,
    }
}

fn message(result: Result<impl std::fmt::Debug, ClientError>) -> String {
    match result {
        Err(ClientError::Failed(err)) => err.message,
        other => panic!("result {other:?}"),
    }
}

/// Go: TestCatalogFiltersToolsAndStreamPostsContract, with the headers Go sends.
#[test]
fn catalog_filters_tools_and_stream_posts_contract() {
    let f = FakeServer::start();
    let c = client(&f.api(), "test-key");
    let models = c.models(&Context::new()).unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(
        models[0].get("id"),
        Some(&Arg::String("test/tools".to_owned()))
    );
    let chunks = collect(&Context::new(), &c, &body("test/tools")).unwrap();
    assert_eq!(content_of(&chunks[0]).as_deref(), Some("pong"));

    let get = &f.seen()[0];
    assert_eq!(
        (get.method.as_str(), get.path.as_str()),
        ("GET", "/api/v1/models")
    );
    assert_eq!(get.header("Accept"), Some("application/json"));
    assert_eq!(
        get.header("Authorization"),
        None,
        "the catalog needs no key"
    );
    assert_eq!(get.header("User-Agent"), Some("Go-http-client/1.1"));

    let post = &f.posts()[0];
    assert_eq!(post.path, "/api/v1/chat/completions");
    assert_eq!(post.header("Authorization"), Some("Bearer test-key"));
    assert_eq!(post.header("Accept"), Some("text/event-stream"));
    assert_eq!(post.header("Content-Type"), Some("application/json"));
    assert_eq!(post.field(&["stream"]), Some(&Arg::Bool(true)));
    assert_eq!(
        post.field(&["stream_options", "include_usage"]),
        Some(&Arg::Bool(true))
    );
}

/// Go: TestHTTPErrorExplainsReasonAndRedactsActualKey.
#[test]
fn http_error_explains_reason_and_redacts_actual_key() {
    let f = FakeServer::start();
    let c = client(&f.api(), "test-key");
    let Err(ClientError::Failed(err)) = collect(&Context::new(), &c, &body("test/http-error"))
    else {
        panic!("no HTTP error");
    };
    assert!(err.message.contains("Unsupported parameter"), "{err:?}");
    assert!(!err.message.contains("test-key"), "{err:?}");
    assert_eq!(err.status, 400);
    assert_eq!(err.retry_after, Some(Duration::ZERO));
    assert_eq!(f.posts().len(), 1);
}

/// Go: TestRetriesTransientHTTPOnlyBeforeAnyStreamedChunk.
#[test]
fn retries_transient_http_only_before_any_streamed_chunk() {
    let f = FakeServer::start();
    let mut c = client(&f.api(), "test-key");
    c.retry_backoff = Duration::ZERO;
    let chunks = collect(&Context::new(), &c, &body("test/retry")).unwrap();
    assert_eq!(content_of(&chunks[0]).as_deref(), Some("pong"));
    assert_eq!(f.posts().len(), 2);
    assert!(collect(&Context::new(), &c, &body("test/partial-error")).is_err());
    assert_eq!(f.posts().len(), 3);
}

/// Go: TestCancelDuringRetryBackoffPreventsSecondRequest. Retry-After: 10 comes
/// through the real headers.
#[test]
fn cancel_during_retry_backoff_prevents_second_request() {
    let f = FakeServer::start();
    let c = client(&f.api(), "test-key");
    let ctx = Context::new();
    thread::scope(|scope| {
        let worker = scope.spawn(|| collect(&ctx, &c, &body("test/retry-wait")));
        let deadline = Instant::now() + Duration::from_secs(3);
        while f.posts().is_empty() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(50));
        let cancelled = Instant::now();
        ctx.cancel();
        let result = worker.join().unwrap();
        assert!(
            cancelled.elapsed() < Duration::from_millis(500),
            "backoff not interrupted"
        );
        assert_eq!(result.err(), Some(ClientError::Cancelled));
    });
    assert_eq!(f.posts().len(), 1);
}

/// Go: TestExternalCancelStopsConsumptionDuringIdleRead.
#[test]
fn external_cancel_stops_consumption_during_idle_read() {
    let f = FakeServer::start();
    let c = client(&f.api(), "test-key");
    let ctx = Context::new();
    let (started, wait_started) = std::sync::mpsc::channel();
    thread::scope(|scope| {
        let worker = scope.spawn(|| {
            c.stream(&ctx, &body("test/hang"), &mut |_| {
                let _ = started.send(());
                Ok(())
            })
        });
        wait_started
            .recv_timeout(Duration::from_secs(2))
            .expect("stream did not start");
        let cancelled = Instant::now();
        ctx.cancel();
        let result = worker.join().unwrap();
        assert!(
            cancelled.elapsed() < Duration::from_millis(500),
            "cancel did not stop the read"
        );
        assert_eq!(result, Err(ClientError::Cancelled));
    });
}

/// Go: TestIdleReadTimeoutFailsTheStream.
#[test]
fn idle_read_timeout_fails_the_stream() {
    let f = FakeServer::start();
    let mut c = Client::with_key(transport(Duration::from_millis(200)), "test-key");
    c.base_url = f.api();
    let start = Instant::now();
    let err = message(collect(&Context::new(), &c, &body("test/hang")));
    assert!(err.contains("network or decoding error"), "{err}");
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "idle timeout not applied"
    );
}

/// The header wait times out too (Go: `ResponseHeaderTimeout`), as a connection error.
#[test]
fn header_timeout_is_a_connection_error() {
    let f = FakeServer::start();
    let mut c = Client::with_key(transport(Duration::from_millis(200)), "test-key");
    c.base_url = f.api();
    let start = Instant::now();
    assert_eq!(
        message(collect(&Context::new(), &c, &body("test/slow-head"))),
        "Cannot connect to OpenRouter (network error or timeout)."
    );
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "header timeout not applied"
    );
}

/// The header wait is one budget (Go: `ResponseHeaderTimeout`), not restarted by each
/// header line that trickles in.
#[test]
fn trickling_headers_time_out() {
    let f = FakeServer::start();
    let mut c = Client::with_key(transport(Duration::from_millis(300)), "test-key");
    c.base_url = f.api();
    let start = Instant::now();
    assert_eq!(
        message(collect(&Context::new(), &c, &body("test/trickle-head"))),
        "Cannot connect to OpenRouter (network error or timeout)."
    );
    assert!(
        start.elapsed() < Duration::from_millis(1500),
        "header budget not applied"
    );
}

/// Go: TestCancelDuringModelCatalog (the headers arrived; the body hangs).
#[test]
fn cancel_during_model_catalog() {
    let f = FakeServer::start();
    let c = client(&format!("{}/hang/api/v1", f.addr), "test-key");
    let ctx = Context::new();
    thread::scope(|scope| {
        let worker = scope.spawn(|| c.models(&ctx));
        thread::sleep(Duration::from_millis(50));
        let cancelled = Instant::now();
        ctx.cancel();
        let result = worker.join().unwrap();
        assert!(
            cancelled.elapsed() < Duration::from_millis(500),
            "catalog cancel blocked"
        );
        assert_eq!(result.err(), Some(ClientError::Cancelled));
    });
}

/// A cancel while waiting for the headers ends the wait too (Go: the request's
/// context).
#[test]
fn cancel_while_waiting_for_headers() {
    let f = FakeServer::start();
    let c = client(&f.api(), "test-key");
    let ctx = Context::new();
    thread::scope(|scope| {
        let worker = scope.spawn(|| collect(&ctx, &c, &body("test/slow-head")));
        let deadline = Instant::now() + Duration::from_secs(3);
        while f.posts().is_empty() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        let cancelled = Instant::now();
        ctx.cancel();
        let result = worker.join().unwrap();
        assert!(
            cancelled.elapsed() < Duration::from_millis(500),
            "header wait not interrupted"
        );
        assert_eq!(result.err(), Some(ClientError::Cancelled));
    });
}

/// Go: TestRedirectIsRefused. Also: a redirected chat request never reaches the
/// other host, so the key can't leak; a 3xx without a Location is an HTTP error, as
/// in Go; and a closed port is a connection error.
#[test]
fn redirect_is_refused() {
    let f = FakeServer::start();
    let c = client(&format!("{}/redirect/api/v1", f.addr), "");
    assert_eq!(
        message(c.models(&Context::new())),
        "OpenRouter redirect refused."
    );

    let other = FakeServer::start();
    *f.shared.redirect_to.lock().unwrap() = format!("{}/steal", other.addr);
    let c = client(&f.api(), "test-key");
    assert_eq!(
        message(collect(&Context::new(), &c, &body("test/redirect"))),
        "OpenRouter redirect refused."
    );
    assert!(
        other.seen().is_empty(),
        "the redirect was followed: {:?}",
        other.seen()
    );

    let c = client(&format!("{}/noloc/api/v1", f.addr), "");
    assert_eq!(
        message(c.models(&Context::new())),
        "OpenRouter HTTP 302: moved without a Location"
    );

    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api/v1", closed.local_addr().unwrap());
    drop(closed);
    let c = client(&base, "test-key");
    assert_eq!(
        message(collect(&Context::new(), &c, &body("test/tools"))),
        "Cannot connect to OpenRouter (network error or timeout)."
    );
}

/// A fake proxy that records the first line of each request and refuses it.
fn fake_proxy() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    let lines = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&lines);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut line = String::new();
            let _ = BufReader::new(&stream).read_line(&mut line);
            seen.lock().unwrap().push(line.trim_end().to_owned());
            let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
        }
    });
    (addr, lines)
}

/// Go: `http.ProxyFromEnvironment` through the real transport: OpenRouter goes through
/// `HTTPS_PROXY` with CONNECT, and a loopback address never uses a proxy.
#[test]
fn https_proxy_is_used_except_for_loopback() {
    let (proxy, lines) = fake_proxy();
    let vars = [("HTTPS_PROXY", proxy.clone()), ("HTTP_PROXY", proxy)];
    let env = ProxyEnv::from_lookup(|name| {
        vars.iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.clone())
    });
    let transport = Arc::new(HttpsTransport::build(Duration::from_secs(5), env));

    let mut c = Client::with_key(Arc::clone(&transport) as Arc<dyn Transport>, "test-key");
    c.base_url = "https://openrouter.invalid/api/v1".to_owned();
    assert_eq!(
        message(c.models(&Context::new())),
        "Cannot connect to OpenRouter (network error or timeout)."
    );
    assert_eq!(
        lines.lock().unwrap().clone(),
        ["CONNECT openrouter.invalid:443 HTTP/1.1"]
    );

    let f = FakeServer::start();
    let mut c = Client::with_key(transport, "test-key");
    c.base_url = f.api();
    assert_eq!(c.models(&Context::new()).map(|m| m.len()), Ok(1));
    assert_eq!(
        lines.lock().unwrap().len(),
        1,
        "loopback went through the proxy"
    );
}

/// The body reader keeps failing after a read error and reports the end once.
#[test]
fn channel_body_reports_errors_and_the_end() {
    let (tx, rx) = sync_channel(4);
    tx.send(Ok(b"ab".to_vec())).unwrap();
    tx.send(Ok(Vec::new())).unwrap();
    let mut body = ChannelBody {
        chunks: rx,
        ctx: Context::new(),
        pending: Vec::new(),
        at: 0,
        done: false,
        failed: false,
        abandoned: Arc::new(AtomicBool::new(false)),
    };
    let mut text = String::new();
    body.read_to_string(&mut text).unwrap();
    assert_eq!(text, "ab");
    assert_eq!(body.read(&mut [0; 4]).unwrap(), 0);

    let (tx, rx) = sync_channel(4);
    tx.send(Err(io::Error::from(io::ErrorKind::TimedOut)))
        .unwrap();
    let mut body = ChannelBody {
        chunks: rx,
        ctx: Context::new(),
        pending: Vec::new(),
        at: 0,
        done: false,
        failed: false,
        abandoned: Arc::new(AtomicBool::new(false)),
    };
    assert!(body.read(&mut [0; 4]).is_err());
    // The sender stays open, so a reader that forgot the failure would wait forever.
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let _ = done_tx.send(body.read(&mut [0; 4]).is_err());
        drop(tx);
    });
    assert_eq!(
        done_rx.recv_timeout(Duration::from_secs(2)),
        Ok(true),
        "an error is not the end"
    );

    let (tx, rx) = sync_channel::<io::Result<Vec<u8>>>(4);
    drop(tx);
    let mut body = ChannelBody {
        chunks: rx,
        ctx: Context::new(),
        pending: Vec::new(),
        at: 0,
        done: false,
        failed: false,
        abandoned: Arc::new(AtomicBool::new(false)),
    };
    assert!(
        body.read(&mut [0; 4]).is_err(),
        "a lost helper is not the end"
    );
}

/// The helper is told to stop once the caller drops the body or cancels a read.
#[test]
fn a_dropped_or_cancelled_body_tells_the_helper_to_stop() {
    let flag = Arc::new(AtomicBool::new(false));
    let (_tx, rx) = sync_channel::<io::Result<Vec<u8>>>(4);
    let body = ChannelBody {
        chunks: rx,
        ctx: Context::new(),
        pending: Vec::new(),
        at: 0,
        done: false,
        failed: false,
        abandoned: Arc::clone(&flag),
    };
    drop(body);
    assert!(flag.load(Ordering::SeqCst), "drop");

    let flag = Arc::new(AtomicBool::new(false));
    let (_tx, rx) = sync_channel::<io::Result<Vec<u8>>>(4);
    let ctx = Context::new();
    ctx.cancel();
    let mut body = ChannelBody {
        chunks: rx,
        ctx,
        pending: Vec::new(),
        at: 0,
        done: false,
        failed: false,
        abandoned: Arc::clone(&flag),
    };
    assert!(body.read(&mut [0; 4]).is_err());
    assert!(flag.load(Ordering::SeqCst), "cancel");
    std::mem::forget(body);
}
