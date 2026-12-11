//! The tests of Go's `internal/openrouter/client_test.go`, in the same order.

use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use super::*;
use crate::openrouter::pyjson::py_dumps;
use crate::openrouter::test_server::FakeServer;
use crate::players::Context;
use crate::tools::{Arg, Args};

fn parse_all(text: &[u8]) -> Result<Vec<Args>, SseError> {
    let mut items = Vec::new();
    parse_sse(text, &mut |m| {
        items.push(m);
        Ok(())
    })?;
    Ok(items)
}

fn body(model: &str) -> Args {
    let mut b = Args::new();
    if !model.is_empty() {
        b.insert("model".to_owned(), Arg::String(model.to_owned()));
    }
    b.insert("messages".to_owned(), Arg::Array(Vec::new()));
    b
}

fn collect(ctx: &Context, c: &Client, b: &Args) -> Result<Vec<Args>, ClientError> {
    let mut chunks = Vec::new();
    c.stream(ctx, b, &mut |m| {
        chunks.push(m);
        Ok(())
    })?;
    Ok(chunks)
}

fn content_of(chunk: &Args) -> String {
    let Some(Arg::Array(choices)) = chunk.get("choices") else {
        return String::new();
    };
    let Some(Arg::Object(choice)) = choices.first() else {
        return String::new();
    };
    let Some(Arg::Object(delta)) = choice.get("delta") else {
        return String::new();
    };
    match delta.get("content") {
        Some(Arg::String(s)) => s.clone(),
        _ => String::new(),
    }
}

fn client(server: &FakeServer, key: &str) -> Client {
    let mut c = Client::with_key(key);
    c.base_url = server.api();
    c
}

/// Go: `TestSSECommentsMultilineUsageAndDone`.
#[test]
fn sse_comments_multiline_usage_and_done() {
    let items = parse_all(
        b": keepalive\r\ndata: {\"choices\":\r\ndata: [], \"usage\":{\"cost\":0.01}}\r\n\r\ndata: [DONE]\n\n",
    )
    .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(
        py_dumps(&Arg::Object(items[0].clone()), false),
        r#"{"choices": [], "usage": {"cost": 0.01}}"#
    );
}

/// Go: `TestSSETruncatedOrInvalidStreamIsError`.
#[test]
fn sse_truncated_or_invalid_stream_is_error() {
    let big = format!("data: {}\n\n", "x".repeat(MAX_SSE_EVENT));
    for text in [
        &b"data: {bad}\n\n"[..],
        b"data: {\"choices\":[]}\n\n",
        b"data: []\n\n",
        b"data: [DONE]",
        b"data: \xff\n\n",
        big.as_bytes(),
    ] {
        assert!(
            parse_all(text).is_err(),
            "{:?} parsed",
            String::from_utf8_lossy(&text[..text.len().min(40)])
        );
    }
}

/// Go: `TestSSEMidstreamErrorIsNotSuccess`.
#[test]
fn sse_midstream_error_is_not_success() {
    let err = parse_all(b"data: {\"error\":{\"message\":\"Provider failed\"}}\n\ndata: [DONE]\n\n")
        .unwrap_err();
    assert!(err.to_string().contains("Provider failed"), "{err}");
}

/// Go: `TestCatalogFiltersToolsAndStreamPostsContract`.
#[test]
fn catalog_filters_tools_and_stream_posts_contract() {
    let f = FakeServer::new();
    let c = client(&f, "test-key");
    let models = c.models(&Context::new()).unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(
        models[0].get("id"),
        Some(&Arg::String("test/tools".to_owned()))
    );
    let chunks = collect(&Context::new(), &c, &body("test/tools")).unwrap();
    assert_eq!(content_of(&chunks[0]), "pong");
    let req = &f.posts()[0];
    assert_eq!(req.path, "/api/v1/chat/completions");
    assert_eq!(req.auth, "Bearer test-key");
    assert_eq!(req.body.get("stream"), Some(&Arg::Bool(true)));
    let Some(Arg::Object(options)) = req.body.get("stream_options") else {
        panic!("body {:?}", req.body);
    };
    assert_eq!(options.get("include_usage"), Some(&Arg::Bool(true)));
}

/// Go: `TestMissingKeyFailsBeforeNetwork`.
#[test]
fn missing_key_fails_before_network() {
    let f = FakeServer::new();
    let c = client(&f, "");
    let err = collect(&Context::new(), &c, &body("x")).unwrap_err();
    assert!(err.to_string().contains("key"), "{err}");
    assert!(f.posts().is_empty(), "request sent without a key");
}

/// Go: `TestHTTPErrorExplainsReasonAndRedactsActualKey`.
#[test]
fn http_error_explains_reason_and_redacts_actual_key() {
    let f = FakeServer::new();
    let c = client(&f, "test-key");
    let err = collect(&Context::new(), &c, &body("test/http-error")).unwrap_err();
    let text = err.to_string();
    assert!(
        text.contains("Unsupported parameter") && !text.contains("test-key"),
        "{text}"
    );
    let ClientError::OpenRouter(e) = &err else {
        panic!("{err:?}");
    };
    assert_eq!(e.status, 400);
    assert_eq!(f.posts().len(), 1);
}

/// Go: `TestRetriesTransientHTTPOnlyBeforeAnyStreamedChunk`.
#[test]
fn retries_transient_http_only_before_any_streamed_chunk() {
    let f = FakeServer::new();
    let mut c = client(&f, "test-key");
    c.retry_backoff = Duration::ZERO;
    let chunks = collect(&Context::new(), &c, &body("test/retry")).unwrap();
    assert_eq!(content_of(&chunks[0]), "pong");
    assert_eq!(f.posts().len(), 2);
    assert!(collect(&Context::new(), &c, &body("test/partial-error")).is_err());
    assert_eq!(f.posts().len(), 3);
}

/// Go: `TestCatalogIsCachedAcrossNewClients`.
#[test]
fn catalog_is_cached_across_new_clients() {
    let f = FakeServer::new();
    let mut first = Client::new();
    first.base_url = f.api();
    let mut models = first.models(&Context::new()).unwrap();
    models[0].insert("id".to_owned(), Arg::String("mutated-by-caller".to_owned()));
    let mut second = Client::new();
    second.base_url = f.api();
    let again = second.models(&Context::new()).unwrap();
    assert_eq!(
        again[0].get("id"),
        Some(&Arg::String("test/tools".to_owned()))
    );
    assert_eq!(f.get_count(), 1);
}

/// Go: `TestCancelDuringRetryBackoffPreventsSecondRequest`.
#[test]
fn cancel_during_retry_backoff_prevents_second_request() {
    let f = FakeServer::new();
    let c = Arc::new(client(&f, "test-key"));
    let ctx = Context::new();
    let (tx, rx) = mpsc::channel();
    {
        let (c, ctx) = (Arc::clone(&c), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(collect(&ctx, &c, &body("test/retry-wait")));
        });
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while f.posts().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(50));
    ctx.cancel();
    let result = rx
        .recv_timeout(Duration::from_millis(500))
        .expect("backoff not interrupted");
    assert_eq!(result.unwrap_err(), ClientError::Cancelled);
    assert_eq!(f.posts().len(), 1);
}

/// Go: `TestExternalCancelStopsConsumptionDuringIdleRead`.
#[test]
fn external_cancel_stops_consumption_during_idle_read() {
    let f = FakeServer::new();
    let c = Arc::new(client(&f, "test-key"));
    let ctx = Context::new();
    let (started_tx, started_rx) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    {
        let (c, ctx) = (Arc::clone(&c), ctx.clone());
        std::thread::spawn(move || {
            let result = c.stream(&ctx, &body("test/hang"), &mut |_| {
                let _ = started_tx.send(());
                Ok(())
            });
            let _ = tx.send(result);
        });
    }
    started_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("stream did not start");
    ctx.cancel();
    let result = rx
        .recv_timeout(Duration::from_millis(500))
        .expect("cancel did not stop the read");
    assert_eq!(result, Err(ClientError::Cancelled));
}

/// Go: `TestIdleReadTimeoutFailsTheStream`.
#[test]
fn idle_read_timeout_fails_the_stream() {
    let f = FakeServer::new();
    let mut c = client(&f, "test-key");
    c.timeout = Duration::from_millis(200);
    let start = Instant::now();
    let err = collect(&Context::new(), &c, &body("test/hang")).unwrap_err();
    assert!(
        err.to_string().contains("network or decoding error"),
        "{err}"
    );
    assert!(
        start.elapsed() <= Duration::from_secs(3),
        "idle timeout not applied"
    );
}

/// Go: `TestCancelDuringModelCatalog`.
#[test]
fn cancel_during_model_catalog() {
    let f = FakeServer::new();
    let mut c = Client::with_key("test-key");
    c.base_url = format!("{}/hang", f.url);
    let c = Arc::new(c);
    let ctx = Context::new();
    let (tx, rx) = mpsc::channel();
    {
        let (c, ctx) = (Arc::clone(&c), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(c.models(&ctx));
        });
    }
    std::thread::sleep(Duration::from_millis(50));
    ctx.cancel();
    let result = rx
        .recv_timeout(Duration::from_millis(500))
        .expect("catalog cancel blocked");
    assert_eq!(result.unwrap_err(), ClientError::Cancelled);
}

/// Go: `TestRedirectIsRefused`.
#[test]
fn redirect_is_refused() {
    let f = FakeServer::new();
    let mut c = Client::new();
    c.base_url = format!("{}/redirect/api/v1", f.url);
    let err = c.models(&Context::new()).unwrap_err();
    assert_eq!(err.to_string(), "OpenRouter redirect refused.");
}

/// Go: `TestConcurrentRequestIsRefused`.
#[test]
fn concurrent_request_is_refused() {
    let c = Client::with_key("k");
    let _running = c.begin().unwrap();
    let err = collect(&Context::new(), &c, &Args::new()).unwrap_err();
    assert!(err.to_string().contains("already running"), "{err}");
}

/// Go: `TestRedactAndRetryAfter`, plus Retry-After values measured with Go 1.27.2.
#[test]
fn redact_and_retry_after() {
    let c = Client::with_key("sk-secret");
    let got = c.redact("bad sk-secret and Authorization: bearer abc.def\u{0}tail");
    assert_eq!(got, "bad [redacted] and Authorization: Bearer [redacted]");
    assert_eq!(c.redact(&"é".repeat(600)).chars().count(), 500);
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_225_600); // 2026-01-01
    for (header, want) in [
        ("0", Some(0)),
        ("1.5", Some(1_500_000_000)),
        ("-3", Some(0)),
        ("inf", Some(30_000_000_000)),
        ("Infinity", Some(30_000_000_000)),
        ("+Inf", Some(30_000_000_000)),
        ("nan", Some(0)),
        ("NaN", Some(0)),
        ("+nan", None),
        ("-nan", None),
        ("1e400", None),
        ("1e-400", Some(0)),
        ("0x1p-2", Some(250_000_000)),
        ("1_0", Some(10_000_000_000)),
        (".5", Some(500_000_000)),
        ("5.", Some(5_000_000_000)),
        ("+.5", Some(500_000_000)),
        (" 2 ", Some(2_000_000_000)),
        ("30.0000000001", Some(30_000_000_000)),
        ("29.9999999999", Some(29_999_999_999)),
        ("Thu, 01 Jan 2026 00:00:10 GMT", Some(10_000_000_000)),
        ("Wed, 31 Dec 2025 23:59:50 GMT", Some(0)),
        ("soon", None),
        ("", None),
        ("1e1", Some(10_000_000_000)),
        ("0x10", None),
    ] {
        let got = parse_retry_after(header, now).map(|d| d.as_nanos());
        assert_eq!(got, want, "Retry-After {header:?}");
    }
}

/// Measured with Go 1.27.2: the Bearer pattern and Go's `unicode.IsPrint`.
#[test]
fn redact_matches_go() {
    let c = Client::with_key("sk-secret");
    for (message, want) in [
        ("BEARER\u{a0}tok rest", "Bearer [redacted] rest"),
        ("Bearer\u{2028}x", "Bearer [redacted]"),
        ("Bearer\u{200b}x y", "Bearer x y"),
        ("bearer  a\tb", "Bearer [redacted] b"),
        ("BearerBearer x", "BearerBearer [redacted]"),
        ("Bearer", "Bearer"),
        ("Bearer ", "Bearer "),
        ("xBearer y", "xBearer [redacted]"),
        (
            "tab\there\u{85}nel\u{ad}soft\u{200b}zw\u{e000}pua\u{e0001}tag\u{378}unassigned",
            "tab here nel soft zw pua tag unassigned",
        ),
        ("Bearer\u{b}v", "Bearer [redacted]"),
    ] {
        assert_eq!(c.redact(message), want, "{message:?}");
    }
}

/// Go: `TestClientReadsKeyFromKeyringLazily`, with a fake keyring.
#[test]
fn client_reads_key_from_keyring_lazily() {
    let f = FakeServer::new();
    let mut c = Client::with_key_source(|| Ok(Some("vault-key".to_owned())));
    c.base_url = f.api();
    collect(&Context::new(), &c, &body("test/tools")).unwrap();
    assert_eq!(f.posts()[0].auth, "Bearer vault-key");
    let failing = Client::with_key_source(|| Err(orchestra_platform::keys::KeyError::Read));
    let err = collect(&Context::new(), &failing, &body("test/tools")).unwrap_err();
    assert_eq!(
        err.to_string(),
        "Unable to read the OpenRouter key from the OS keyring."
    );
}
