//! Go: `internal/openrouter/client_test.go`. Go's tests run an `httptest` server; here
//! a fake [`Transport`] answers the same way, so no request leaves the process.

use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::openrouter::json::py_dumps;

fn parse_all(text: &[u8]) -> Result<Vec<Object>, SseError<()>> {
    let mut items = Vec::new();
    parse_sse(Cursor::new(text.to_vec()), |m| {
        items.push(m);
        Ok(())
    })?;
    Ok(items)
}

fn stream_error(result: Result<Vec<Object>, SseError<()>>) -> String {
    match result {
        Err(SseError::Stream(err)) => err.message,
        other => panic!("result {other:?}"),
    }
}

/// Go: TestSSECommentsMultilineUsageAndDone.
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

/// Go: TestSSETruncatedOrInvalidStreamIsError, with Go's message for each.
#[test]
fn sse_truncated_or_invalid_stream_is_error() {
    let mut big = b"data: ".to_vec();
    big.extend(std::iter::repeat_n(b'x', MAX_SSE_EVENT));
    big.extend(b"\n\n");
    let cases: [(&[u8], &str); 6] = [
        (b"data: {bad}\n\n", "Invalid JSON in OpenRouter stream."),
        (
            b"data: {\"choices\":[]}\n\n",
            "OpenRouter stream ended before [DONE].",
        ),
        (b"data: []\n\n", "Expected an object in OpenRouter stream."),
        (b"data: [DONE]", "OpenRouter stream ended before [DONE]."),
        (b"data: \xff\n\n", "Invalid UTF-8 in OpenRouter stream."),
        (&big, "OpenRouter SSE event exceeds 2 MiB."),
    ];
    for (text, want) in cases {
        assert_eq!(
            stream_error(parse_all(text)),
            want,
            "{:?}",
            String::from_utf8_lossy(&text[..text.len().min(40)])
        );
    }
}

#[test]
fn sse_details_follow_go() {
    // The size counts every line of one event, comments too.
    let mut text = b": ".to_vec();
    text.extend(std::iter::repeat_n(b'x', MAX_SSE_EVENT - 20));
    text.extend(b"\ndata: {\"a\":\"0123456789\"}\n\n");
    assert_eq!(
        stream_error(parse_all(&text)),
        "OpenRouter SSE event exceeds 2 MiB."
    );
    // "data:" without a space, \r\r\n endings, other fields ignored.
    let items = parse_all(b"event: x\ndata:{\"a\":1}\r\r\nid: 5\n\ndata: [DONE]\r\n\r\n").unwrap();
    assert_eq!(
        py_dumps(&Arg::Object(items[0].clone()), false),
        r#"{"a": 1}"#
    );
    // A false-like error is no error; a string error is its text.
    assert_eq!(
        parse_all(b"data: {\"error\":null}\n\ndata: [DONE]\n\n")
            .map(|v| v.len())
            .ok(),
        Some(1)
    );
    assert_eq!(
        stream_error(parse_all(b"data: {\"error\":\"boom\"}\n\n")),
        "boom"
    );
    assert_eq!(
        stream_error(parse_all(b"data: {\"error\":{\"code\":1}}\n\n")),
        "OpenRouter stream failed"
    );
    assert_eq!(
        stream_error(parse_all(b"data: {\"error\":{\"message\":5}}\n\n")),
        "5"
    );
    assert_eq!(
        stream_error(parse_all(b"data: {} {}\n\n")),
        "Invalid JSON in OpenRouter stream."
    );
}

/// Go: TestSSEMidstreamErrorIsNotSuccess.
#[test]
fn sse_midstream_error_is_not_success() {
    let err = stream_error(parse_all(
        b"data: {\"error\":{\"message\":\"Provider failed\"}}\n\ndata: [DONE]\n\n",
    ));
    assert!(err.contains("Provider failed"), "{err}");
}

// ------------------------------------------------------------------ fake transport

struct Recorded {
    path: String,
    auth: String,
    body: Object,
}

/// Go: `fakeServer`.
#[derive(Default)]
struct Fake {
    posts: Mutex<Vec<Recorded>>,
    gets: AtomicUsize,
}

const HOST: &str = "http://fake.invalid";
const CATALOG_BODY: &str = r#"{"data": [{"id": "test/tools", "supported_parameters": ["tools"], "context_length": 8192},
    {"id": "test/plain", "supported_parameters": []}]}"#;
const PONG: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"pong\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

/// A body that sends `first`, then waits for `ctx` (an error once it is cancelled), then
/// sends `rest`; or fails with `stall` instead of waiting.
struct SlowBody {
    first: Cursor<Vec<u8>>,
    ctx: Context,
    stall: Option<io::ErrorKind>,
    rest: Option<Cursor<Vec<u8>>>,
}

impl Read for SlowBody {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.first.read(buf)?;
        if n > 0 {
            return Ok(n);
        }
        if let Some(kind) = self.stall {
            return Err(io::Error::from(kind));
        }
        if self.rest.is_none() {
            return Ok(0);
        }
        if self.ctx.wait_timeout(Duration::from_secs(5)) {
            return Err(io::Error::from(io::ErrorKind::ConnectionAborted));
        }
        self.rest.take().map_or(Ok(0), |mut rest| rest.read(buf))
    }
}

fn response(status: u16, retry_after: &str, body: impl Into<Vec<u8>>) -> HttpResponse {
    HttpResponse {
        status,
        retry_after: retry_after.to_owned(),
        body: Box::new(Cursor::new(body.into())),
    }
}

fn slow(ctx: &Context, first: &str, stall: Option<io::ErrorKind>, rest: &str) -> HttpResponse {
    HttpResponse {
        status: 200,
        retry_after: String::new(),
        body: Box::new(SlowBody {
            first: Cursor::new(first.as_bytes().to_vec()),
            ctx: ctx.clone(),
            stall,
            rest: Some(Cursor::new(rest.as_bytes().to_vec())),
        }),
    }
}

impl Transport for Fake {
    fn open(&self, ctx: &Context, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        let path = request
            .url
            .strip_prefix(HOST)
            .unwrap_or(&request.url)
            .to_owned();
        if request.method == "GET" {
            self.gets.fetch_add(1, Ordering::SeqCst);
            if path == "/redirect/api/v1/models" {
                return Err(TransportError::Redirect);
            }
            if path.starts_with("/hang/") {
                return Ok(slow(ctx, "", None, CATALOG_BODY));
            }
            return Ok(response(200, "", CATALOG_BODY));
        }
        let body = match request.body.as_deref().map(tools::decode) {
            Some(Ok(Arg::Object(body))) => body,
            _ => Object::new(),
        };
        let model = match body.get("model") {
            Some(Arg::String(m)) => m.clone(),
            _ => String::new(),
        };
        let retries = {
            let mut posts = self.posts.lock().unwrap();
            posts.push(Recorded {
                path,
                auth: request.authorization.unwrap_or_default(),
                body,
            });
            posts
                .iter()
                .filter(|p| p.body.get("model") == Some(&Arg::String("test/retry".into())))
                .count()
        };
        let error_body = r#"{"error":{"message":"Unsupported parameter for test-key"}}"#;
        match model.as_str() {
            "test/http-error" => Ok(response(400, "0", error_body)),
            "test/retry-wait" => Ok(response(429, "10", error_body)),
            "test/retry" if retries == 1 => Ok(response(429, "0", error_body)),
            "test/server-error" => Ok(response(503, "", "not json")),
            "test/partial-error" => Ok(response(
                200,
                "",
                "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"},\"finish_reason\":null}]}\n\ndata: {\"error\":{\"code\":503,\"message\":\"unavailable\"}}\n\n",
            )),
            "test/hang" => Ok(slow(
                ctx,
                "data: {\"choices\":[{\"delta\":{\"content\":\"waiting\"},\"finish_reason\":null}]}\n\n",
                None,
                PONG,
            )),
            "test/idle" => Ok(slow(
                ctx,
                "data: {\"choices\":[{\"delta\":{\"content\":\"waiting\"},\"finish_reason\":null}]}\n\n",
                Some(io::ErrorKind::TimedOut),
                "",
            )),
            "test/offline" => Err(TransportError::Network),
            _ => Ok(response(200, "", PONG)),
        }
    }
}

impl Fake {
    fn post_count(&self) -> usize {
        self.posts.lock().unwrap().len()
    }
}

fn client_for(fake: &Arc<Fake>, key: &str, base: &str) -> Client {
    let mut c = Client::with_key(Arc::clone(fake) as Arc<dyn Transport>, key);
    c.base_url = format!("{HOST}{base}");
    c
}

/// A base URL no other test shares, so the process-wide catalog cache can't mix tests.
fn unique_base(prefix: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    format!("{prefix}/t{}/api/v1", NEXT.fetch_add(1, Ordering::SeqCst))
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

fn content_of(chunk: &Object) -> String {
    let Some(Arg::Array(choices)) = chunk.get("choices") else {
        panic!("chunk {chunk:?}");
    };
    let Some(Arg::Object(choice)) = choices.first() else {
        panic!("chunk {chunk:?}");
    };
    let Some(Arg::Object(delta)) = choice.get("delta") else {
        panic!("chunk {chunk:?}");
    };
    match delta.get("content") {
        Some(Arg::String(text)) => text.clone(),
        _ => panic!("chunk {chunk:?}"),
    }
}

fn failure(result: Result<impl fmt::Debug, ClientError>) -> Error {
    match result {
        Err(ClientError::Failed(err)) => err,
        other => panic!("result {other:?}"),
    }
}

/// Go: TestCatalogFiltersToolsAndStreamPostsContract.
#[test]
fn catalog_filters_tools_and_stream_posts_contract() {
    let fake = Arc::new(Fake::default());
    let c = client_for(&fake, "test-key", &unique_base(""));
    let models = c.models(&Context::new()).unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].get("id"), Some(&Arg::String("test/tools".into())));
    let chunks = collect(&Context::new(), &c, &body("test/tools")).unwrap();
    assert_eq!(content_of(&chunks[0]), "pong");
    let posts = fake.posts.lock().unwrap();
    assert!(
        posts[0].path.ends_with("/api/v1/chat/completions"),
        "{}",
        posts[0].path
    );
    assert_eq!(posts[0].auth, "Bearer test-key");
    assert_eq!(posts[0].body.get("stream"), Some(&Arg::Bool(true)));
    assert_eq!(
        posts[0].body.get("stream_options"),
        Some(&Arg::Object(Object::from([(
            "include_usage".to_owned(),
            Arg::Bool(true)
        )])))
    );
}

/// Go: TestMissingKeyFailsBeforeNetwork.
#[test]
fn missing_key_fails_before_network() {
    let fake = Arc::new(Fake::default());
    let c = client_for(&fake, "", &unique_base(""));
    let err = failure(collect(&Context::new(), &c, &body("x")));
    assert_eq!(
        err.message,
        "OpenRouter API key is missing. Run: orchestra openrouter-key"
    );
    assert_eq!(fake.post_count(), 0, "request sent without a key");
}

/// Go: TestHTTPErrorExplainsReasonAndRedactsActualKey.
#[test]
fn http_error_explains_reason_and_redacts_actual_key() {
    let fake = Arc::new(Fake::default());
    let c = client_for(&fake, "test-key", &unique_base(""));
    let err = failure(collect(&Context::new(), &c, &body("test/http-error")));
    assert_eq!(
        err.message,
        "OpenRouter HTTP 400: Unsupported parameter for [redacted]"
    );
    assert_eq!(err.status, 400);
    assert_eq!(fake.post_count(), 1);
}

#[test]
fn error_bodies_are_read_like_go() {
    let cases: [(&[u8], Option<&str>); 9] = [
        (br#"{"error":{"message":"m"}}"#, Some("m")),
        (br#"{"ERROR":{"message":"m"}}"#, Some("m")),
        (br#"{"error":{"Message":"m"}}"#, None),
        (br#"{"error":"m"}"#, None),
        (br#"{"error":null}"#, None),
        (br#"{"error":{"message":5}}"#, None),
        (br#"[]"#, None),
        (br#"{"error":{"message":"m"}} x"#, None),
        (b"null", None),
    ];
    for (raw, want) in cases {
        assert_eq!(
            error_body_message(raw).as_deref(),
            want,
            "{}",
            String::from_utf8_lossy(raw)
        );
    }
    let fake = Arc::new(Fake::default());
    let mut c = client_for(&fake, "test-key", &unique_base(""));
    c.retry_backoff = Duration::ZERO;
    let err = failure(collect(&Context::new(), &c, &body("test/server-error")));
    assert_eq!(
        err.message,
        "OpenRouter HTTP 503: Check credentials, credit, model access or rate limits."
    );
    assert_eq!(
        fake.post_count(),
        3,
        "5xx is retried, three attempts in all"
    );
}

/// Go: TestRetriesTransientHTTPOnlyBeforeAnyStreamedChunk.
#[test]
fn retries_transient_http_only_before_any_streamed_chunk() {
    let fake = Arc::new(Fake::default());
    let mut c = client_for(&fake, "test-key", &unique_base(""));
    c.retry_backoff = Duration::ZERO;
    let chunks = collect(&Context::new(), &c, &body("test/retry")).unwrap();
    assert_eq!(content_of(&chunks[0]), "pong");
    assert_eq!(fake.post_count(), 2);
    let err = failure(collect(&Context::new(), &c, &body("test/partial-error")));
    assert_eq!(err.message, "unavailable");
    assert_eq!(fake.post_count(), 3);
}

/// Go: TestCatalogIsCachedAcrossNewClients.
#[test]
fn catalog_is_cached_across_new_clients() {
    let fake = Arc::new(Fake::default());
    let base = unique_base("");
    let first = client_for(&fake, "", &base);
    let mut models = first.models(&Context::new()).unwrap();
    models[0].insert("id".to_owned(), Arg::String("mutated-by-caller".into()));
    let second = client_for(&fake, "", &base);
    let again = second.models(&Context::new()).unwrap();
    assert_eq!(again[0].get("id"), Some(&Arg::String("test/tools".into())));
    assert_eq!(fake.gets.load(Ordering::SeqCst), 1);
}

/// Go: TestCancelDuringRetryBackoffPreventsSecondRequest.
#[test]
fn cancel_during_retry_backoff_prevents_second_request() {
    let fake = Arc::new(Fake::default());
    let c = client_for(&fake, "test-key", &unique_base(""));
    let ctx = Context::new();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| collect(&ctx, &c, &body("test/retry-wait")));
        let deadline = Instant::now() + Duration::from_secs(3);
        while fake.post_count() == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(50));
        let cancelled = Instant::now();
        ctx.cancel();
        let result = worker.join().unwrap();
        assert!(
            cancelled.elapsed() < Duration::from_millis(500),
            "backoff not interrupted"
        );
        assert_eq!(result.err(), Some(ClientError::Cancelled));
    });
    assert_eq!(fake.post_count(), 1);
}

/// Go: TestExternalCancelStopsConsumptionDuringIdleRead.
#[test]
fn external_cancel_stops_consumption_during_idle_read() {
    let fake = Arc::new(Fake::default());
    let c = client_for(&fake, "test-key", &unique_base(""));
    let ctx = Context::new();
    let (started, wait_started) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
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

/// Go: TestIdleReadTimeoutFailsTheStream. The transport times the read out; the client
/// reports it like any read failure.
#[test]
fn idle_read_timeout_fails_the_stream() {
    let fake = Arc::new(Fake::default());
    let c = client_for(&fake, "test-key", &unique_base(""));
    let err = failure(collect(&Context::new(), &c, &body("test/idle")));
    assert_eq!(
        err.message,
        "OpenRouter stream failed (network or decoding error)."
    );
    assert_eq!(
        fake.post_count(),
        1,
        "a failure after a chunk is not retried"
    );
}

/// Go: TestCancelDuringModelCatalog.
#[test]
fn cancel_during_model_catalog() {
    let fake = Arc::new(Fake::default());
    let c = client_for(&fake, "test-key", &unique_base("/hang"));
    let ctx = Context::new();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| c.models(&ctx));
        std::thread::sleep(Duration::from_millis(50));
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

/// Go: TestRedirectIsRefused, plus a connection failure.
#[test]
fn redirect_is_refused() {
    let fake = Arc::new(Fake::default());
    let c = client_for(&fake, "", "/redirect/api/v1");
    assert_eq!(
        failure(c.models(&Context::new())).message,
        "OpenRouter redirect refused."
    );
    let c = client_for(&fake, "test-key", &unique_base(""));
    assert_eq!(
        failure(collect(&Context::new(), &c, &body("test/offline"))).message,
        "Cannot connect to OpenRouter (network error or timeout)."
    );
}

/// Go: TestConcurrentRequestIsRefused.
#[test]
fn concurrent_request_is_refused() {
    let fake = Arc::new(Fake::default());
    let c = client_for(&fake, "k", &unique_base(""));
    let active = c.begin().unwrap();
    let err = failure(collect(&Context::new(), &c, &Object::new()));
    assert_eq!(err.message, "A request is already running.");
    drop(active);
    assert!(collect(&Context::new(), &c, &body("test/tools")).is_ok());
}

/// Go: TestRedactAndRetryAfter (the redaction half; Retry-After is tested in
/// `retry_after.rs`). Like Go, the key is replaced wherever it appears, also inside
/// words of Orchestra's own messages.
#[test]
fn redact_hides_the_key_and_bearer_credentials() {
    let fake = Arc::new(Fake::default());
    let c = client_for(&fake, "sk-secret", "");
    let got = c.redact("bad sk-secret and Authorization: bearer abc.def\x00tail");
    assert_eq!(got, "bad [redacted] and Authorization: Bearer [redacted]");
    assert_eq!(c.redact(&"é".repeat(600)).chars().count(), 500);
    assert_eq!(
        c.redact("BEARER\u{3000}tok\u{2028}x Bearer\tq Bearerless\u{a0}"),
        "Bearer [redacted] x Bearer [redacted] Bearerless "
    );
    assert_eq!(c.redact("a\u{200b}b\u{e000}c\u{feff}d\u{85}e"), "a b c d e");
    assert_eq!(c.redact("bearerbearer x"), "bearerBearer [redacted]");
    assert_eq!(c.redact("Bearer  Bearer x"), "Bearer [redacted] x");
    let short = client_for(&fake, "k", "");
    assert_eq!(short.redact("Check"), "Chec[redacted]");
}

/// Go: TestClientReadsKeyFromKeyringLazily, with a key source instead of the keyring.
#[test]
fn client_reads_key_lazily() {
    let fake = Arc::new(Fake::default());
    let reads = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&reads);
    let mut c = Client::with_key_source(
        Arc::clone(&fake) as Arc<dyn Transport>,
        Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(Some("vault-key".to_owned()))
        }),
    );
    c.base_url = format!("{HOST}{}", unique_base(""));
    c.models(&Context::new()).unwrap();
    assert_eq!(reads.load(Ordering::SeqCst), 0, "the catalog needs no key");
    collect(&Context::new(), &c, &body("test/tools")).unwrap();
    collect(&Context::new(), &c, &body("test/tools")).unwrap();
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert_eq!(fake.posts.lock().unwrap()[0].auth, "Bearer vault-key");
    assert_eq!(
        c.redact("vault-key leaked"),
        "[redacted] leaked",
        "a key read from the keyring is redacted too"
    );

    let failing = Client::with_key_source(
        Arc::clone(&fake) as Arc<dyn Transport>,
        Arc::new(|| Err("Unable to read the OpenRouter key from the OS keyring.".to_owned())),
    );
    assert_eq!(
        failure(collect(&Context::new(), &failing, &body("test/tools"))).message,
        "Unable to read the OpenRouter key from the OS keyring."
    );
}

#[test]
fn request_debug_hides_the_key() {
    let request = HttpRequest {
        method: "POST",
        url: "u".to_owned(),
        accept: "a",
        authorization: Some("Bearer sk-secret".to_owned()),
        body: Some(b"{}".to_vec()),
    };
    let text = format!("{request:?}");
    assert!(
        !text.contains("sk-secret") && text.contains("[redacted]"),
        "{text}"
    );
}
