//! The OpenRouter HTTPS client (Go: `internal/openrouter/client.go`): Server-Sent Events
//! chat streaming with retries, and the tool-capable model catalog.
//!
//! `ureq` is blocking, so every request runs on a worker thread that hands the response
//! over a channel. The caller waits on the channel and on the turn's [`Context`], so a
//! cancel returns at once, as Go's context does; the worker notices at its next read
//! (at most one read timeout later) and drops the connection.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, BufRead, BufReader, Read};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use orchestra_platform::keys::{self, KeyError};
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

use super::isprint::is_print;
use super::proxy::ProxyEnv;
use super::pyjson::{go_marshal, go_parse_float, py_str, truthy};
use crate::gobytes::trim_space;
use crate::players::Context;
use crate::tools::{Arg, Args, decode, decode_prefix};

/// OpenRouter's public API (Go: `DefaultBaseURL`).
pub const DEFAULT_BASE_URL: &str = "https://openrouter.ai/api/v1";

/// Go's `maxSSEEvent`: the largest event, in bytes.
pub(super) const MAX_SSE_EVENT: usize = 2 * 1024 * 1024;
/// Go's `maxCatalog`.
const MAX_CATALOG: usize = 8 * 1024 * 1024;
/// Go's `maxErrorBody`.
const MAX_ERROR_BODY: usize = 64 * 1024;
/// Go's `maxRetryDelay`.
const MAX_RETRY_DELAY: Duration = Duration::from_secs(30);
/// Go's `attempts`.
const ATTEMPTS: u32 = 3;
/// Go's `catalogEntries`: the most base URLs whose catalog is kept.
const CATALOG_ENTRIES: usize = 32;
/// How often a waiting caller checks its context.
const POLL: Duration = Duration::from_millis(10);
/// Go's `bufio.NewReaderSize(r, 64*1024)` in `ParseSSE`, and the worker's read size.
const READ_SIZE: usize = 64 * 1024;
/// What Go's HTTP client sends over HTTP/1.1 (it uses `Go-http-client/2.0` over HTTP/2).
const USER_AGENT: &str = "Go-http-client/1.1";

const CANNOT_CONNECT: &str = "Cannot connect to OpenRouter (network error or timeout).";
const STREAM_FAILED: &str = "OpenRouter stream failed (network or decoding error).";
const INVALID_CATALOG: &str = "Invalid OpenRouter model catalog.";

/// An OpenRouter failure (Go: `Error`): the HTTP status (0 if none), and the server's
/// `Retry-After` when it sent one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    /// The message shown to the user.
    pub message: String,
    /// The HTTP status, or 0.
    pub status: u16,
    /// The server's `Retry-After`.
    pub retry_after: Option<Duration>,
}

impl Error {
    /// Go's `newError`.
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: 0,
            retry_after: None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// What a request returns instead of its result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientError {
    /// OpenRouter or the network failed, in Go's words.
    OpenRouter(Error),
    /// The context was cancelled (Go: `context.Canceled`).
    Cancelled,
    /// The key couldn't be read from the keyring (Go: `CredentialError`).
    Key(KeyError),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OpenRouter(e) => f.write_str(&e.message),
            Self::Cancelled => f.write_str("context canceled"),
            Self::Key(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<Error> for ClientError {
    fn from(e: Error) -> Self {
        Self::OpenRouter(e)
    }
}

fn fail(message: &str) -> ClientError {
    ClientError::OpenRouter(Error::new(message))
}

/// Why [`parse_sse`] stopped.
#[derive(Debug)]
pub(crate) enum SseError {
    /// The stream was bad, in Go's words.
    Bad(Error),
    /// Reading failed.
    Io(io::Error),
    /// The caller's function returned this error.
    Consumer(ClientError),
}

impl fmt::Display for SseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bad(e) => write!(f, "{e}"),
            Self::Io(e) => write!(f, "{e}"),
            Self::Consumer(e) => write!(f, "{e}"),
        }
    }
}

/// Where the key comes from: the OS keyring, or a fake in tests.
type KeySource = fn() -> Result<Option<String>, KeyError>;

/// Talks to OpenRouter over HTTPS with SSE streaming (Go: `Client`). Transient HTTP
/// failures (429, 5xx) are retried only before the first streamed chunk. Set the
/// public fields before the first request.
pub struct Client {
    /// The API base URL.
    pub base_url: String,
    /// The connect, response-header and idle-read timeout.
    pub timeout: Duration,
    /// The first retry delay, doubled for each later one.
    pub retry_backoff: Duration,
    /// How long a fetched catalog is kept.
    pub catalog_ttl: Duration,
    /// The key once read; `None` until then (Go: `key`, `hasKey`).
    key: Mutex<Option<String>>,
    key_source: KeySource,
    /// A request is running (Go: `active`).
    active: Mutex<bool>,
    /// Made at the first request, from the settings then (Go: `httpClient`).
    agent: OnceLock<Option<Agent>>,
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Client {
    /// Go's `NewClient`: the key is read from the OS keyring when a chat request first
    /// needs it. The catalog needs no key.
    #[must_use]
    pub fn new() -> Self {
        Self::with_key_source(keys::get_key)
    }

    /// Go's `NewClientWithKey`: a client using `key` instead of the keyring.
    #[must_use]
    pub fn with_key(key: &str) -> Self {
        let c = Self::new();
        *c.key.lock().unwrap_or_else(PoisonError::into_inner) = Some(key.to_owned());
        c
    }

    /// A client that reads its key from `source` when first needed (tests use a fake
    /// keyring this way).
    #[must_use]
    pub fn with_key_source(source: KeySource) -> Self {
        Self {
            base_url: DEFAULT_BASE_URL.to_owned(),
            timeout: Duration::from_secs(30),
            retry_backoff: Duration::from_millis(500),
            catalog_ttl: Duration::from_secs(300),
            key: Mutex::new(None),
            key_source: source,
            active: Mutex::new(false),
            agent: OnceLock::new(),
        }
    }

    fn base(&self) -> &str {
        self.base_url.trim_end_matches('/')
    }

    /// Go's `httpClient`: no redirects followed, Go's timeouts, the proxy Go would pick
    /// and the operating system's certificate checks. `None` when no connection can be
    /// made (a proxy Go would refuse), which fails each request as a network error.
    fn agent(&self) -> Option<&Agent> {
        self.agent
            .get_or_init(|| {
                let proxy = match ProxyEnv::from_env().proxy_for(self.base()) {
                    Ok(Some(url)) => Some(ureq::Proxy::new(&url).ok()?),
                    Ok(None) => None,
                    Err(_) => return None,
                };
                let tls = TlsConfig::builder()
                    .root_certs(RootCerts::PlatformVerifier)
                    .build();
                Some(
                    Agent::config_builder()
                        .http_status_as_error(false)
                        .max_redirects(0)
                        .max_redirects_will_error(false)
                        .timeout_connect(Some(self.timeout))
                        .timeout_recv_response(Some(self.timeout))
                        .timeout_per_read(Some(self.timeout))
                        .user_agent(USER_AGENT)
                        .tls_config(tls)
                        .proxy(proxy)
                        .build()
                        .new_agent(),
                )
            })
            .as_ref()
    }

    /// Go's `redact`: removes the key and any Bearer credential, replaces characters
    /// that aren't printable with spaces and keeps at most 500 characters.
    pub(crate) fn redact(&self, message: &str) -> String {
        let key = self
            .key
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .unwrap_or_default();
        let mut message = if key.is_empty() {
            message.to_owned()
        } else {
            message.replace(&key, "[redacted]")
        };
        message = redact_bearer(&message);
        message
            .chars()
            .map(|c| if is_print(c) { c } else { ' ' })
            .take(500)
            .collect()
    }

    /// Go's `getKey`.
    fn get_key(&self) -> Result<String, ClientError> {
        let mut key = self.key.lock().unwrap_or_else(PoisonError::into_inner);
        if key.is_none() {
            let read = (self.key_source)().map_err(ClientError::Key)?;
            *key = Some(read.unwrap_or_default());
        }
        match key.as_deref() {
            Some(k) if !k.is_empty() => Ok(k.to_owned()),
            _ => Err(fail(
                "OpenRouter API key is missing. Run: orchestra openrouter-key",
            )),
        }
    }

    /// Go's `begin`: refuses a second request while one runs; the guard ends it.
    pub(crate) fn begin(&self) -> Result<Running<'_>, ClientError> {
        let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        if *active {
            return Err(fail("A request is already running."));
        }
        *active = true;
        Ok(Running(self))
    }

    /// Go's `open`: sends one request, a chat POST when `body` is given, and returns
    /// the body of a 2xx answer.
    fn open<'a>(
        &self,
        ctx: &'a Context,
        endpoint: &str,
        body: Option<&Args>,
        key: &str,
    ) -> Result<Pipe<'a>, ClientError> {
        let payload = match body {
            Some(b) => Some(
                go_marshal(&Arg::Object(b.clone()))
                    .map_err(|_| fail("Cannot encode the OpenRouter request."))?,
            ),
            None => None,
        };
        let agent = self.agent().ok_or_else(|| fail(CANNOT_CONNECT))?.clone();
        let request = Request {
            url: format!("{}{endpoint}", self.base()),
            key: payload.as_ref().map(|_| key.to_owned()),
            payload,
        };
        let (tx, rx) = mpsc::sync_channel(4);
        std::thread::Builder::new()
            .name("openrouter-http".to_owned())
            .spawn(move || request.run(&agent, &tx))
            .map_err(|_| fail(CANNOT_CONNECT))?;
        let mut pipe = Pipe::new(rx, ctx);
        let head = match pipe.next() {
            Some(Msg::Head(head)) => head,
            _ if ctx.is_cancelled() => return Err(ClientError::Cancelled),
            _ => return Err(fail(CANNOT_CONNECT)),
        };
        if matches!(head.status, 301 | 302 | 303 | 307 | 308) && head.location {
            return Err(fail("OpenRouter redirect refused."));
        }
        if !(200..=299).contains(&head.status) {
            return Err(ClientError::OpenRouter(self.http_error(&head, pipe)));
        }
        Ok(pipe)
    }

    /// Go's `httpError`: the status, the server's message when its body has one, and
    /// its `Retry-After`.
    fn http_error(&self, head: &Head, pipe: Pipe<'_>) -> Error {
        let retry_after = head
            .retry_after
            .as_deref()
            .and_then(|h| parse_retry_after(h, SystemTime::now()));
        let mut message = "Check credentials, credit, model access or rate limits.".to_owned();
        let mut raw = Vec::new();
        let read = pipe.take(MAX_ERROR_BODY as u64 + 1).read_to_end(&mut raw);
        if read.is_ok()
            && raw.len() <= MAX_ERROR_BODY
            && let Some(m) = error_body_message(&raw)
        {
            message = self.redact(&m);
        }
        Error {
            message: format!("OpenRouter HTTP {}: {message}", head.status),
            status: head.status,
            retry_after,
        }
    }

    /// Go's `redactErr`: OpenRouter errors are redacted, any other error hidden.
    fn redact_err(&self, err: ClientError) -> ClientError {
        match err {
            ClientError::OpenRouter(e) => ClientError::OpenRouter(Error {
                message: self.redact(&e.message),
                status: e.status,
                retry_after: e.retry_after,
            }),
            other => other,
        }
    }

    /// Go's `Stream`: posts `body` to `/chat/completions` with streaming and usage on,
    /// and calls `f` for every chunk on this thread. A transient HTTP error is retried
    /// (three attempts, `Retry-After` or doubling backoff, at most 30 seconds) only if
    /// no chunk was delivered. Cancelling `ctx` stops the request and any backoff.
    ///
    /// # Errors
    ///
    /// What `f` returned, unchanged; [`ClientError::Cancelled`]; or the failure.
    pub fn stream(
        &self,
        ctx: &Context,
        body: &Args,
        f: &mut dyn FnMut(Args) -> Result<(), ClientError>,
    ) -> Result<(), ClientError> {
        let _running = self.begin()?;
        let key = self.get_key()?;
        let mut payload = body.clone();
        payload.insert("stream".to_owned(), Arg::Bool(true));
        payload.insert(
            "stream_options".to_owned(),
            Arg::Object(BTreeMap::from([(
                "include_usage".to_owned(),
                Arg::Bool(true),
            )])),
        );
        let mut attempt = 0u32;
        loop {
            let mut streamed = false;
            let result = self.stream_once(ctx, &payload, &key, &mut |chunk| {
                streamed = true;
                f(chunk)
            });
            let err = match result {
                Ok(()) => return Ok(()),
                Err(Once::Consumer(e)) => return Err(e),
                Err(Once::Failed(e)) => e,
            };
            if ctx.is_cancelled() {
                return Err(ClientError::Cancelled);
            }
            let ClientError::OpenRouter(oe) = &err else {
                return Err(err);
            };
            let transient = oe.status == 429 || (500..600).contains(&oe.status);
            if streamed || attempt == ATTEMPTS - 1 || !transient {
                return Err(err);
            }
            let delay = oe
                .retry_after
                .unwrap_or_else(|| self.retry_backoff.saturating_mul(1 << attempt))
                .min(MAX_RETRY_DELAY);
            if ctx.wait_timeout(delay) {
                return Err(ClientError::Cancelled);
            }
            attempt += 1;
        }
    }

    /// Go's `streamOnce`.
    fn stream_once(
        &self,
        ctx: &Context,
        payload: &Args,
        key: &str,
        f: &mut dyn FnMut(Args) -> Result<(), ClientError>,
    ) -> Result<(), Once> {
        let pipe = self
            .open(ctx, "/chat/completions", Some(payload), key)
            .map_err(|e| Once::Failed(self.redact_err(e)))?;
        match parse_sse(pipe, f) {
            Ok(()) => Ok(()),
            Err(SseError::Consumer(e)) => Err(Once::Consumer(e)),
            Err(_) if ctx.is_cancelled() => Err(Once::Failed(ClientError::Cancelled)),
            Err(SseError::Bad(e)) => Err(Once::Failed(self.redact_err(e.into()))),
            // An idle timeout and every other read error read the same.
            Err(SseError::Io(_)) => Err(Once::Failed(fail(STREAM_FAILED))),
        }
    }

    /// Go's `Client.Models`: the public catalog filtered to models that advertise tool
    /// support. It needs no key and is cached process-wide per base URL.
    ///
    /// # Errors
    ///
    /// [`ClientError::Cancelled`], or the failure in Go's words.
    pub fn models(&self, ctx: &Context) -> Result<Vec<Args>, ClientError> {
        let base = self.base().to_owned();
        if let Some(models) = cached_catalog(&base) {
            return Ok(models);
        }
        let _running = self.begin()?;
        let pipe = self
            .open(ctx, "/models", None, "")
            .map_err(|e| self.redact_err(e))?;
        let mut raw = Vec::new();
        if pipe
            .take(MAX_CATALOG as u64 + 1)
            .read_to_end(&mut raw)
            .is_err()
        {
            if ctx.is_cancelled() {
                return Err(ClientError::Cancelled);
            }
            return Err(fail(STREAM_FAILED));
        }
        if raw.len() > MAX_CATALOG {
            return Err(fail("Model catalog is too large."));
        }
        let models = filter_catalog(&raw)?;
        let mut cache = CATALOG.lock().unwrap_or_else(PoisonError::into_inner);
        if cache.len() >= CATALOG_ENTRIES {
            cache.clear();
        }
        let expires = Instant::now().checked_add(self.catalog_ttl);
        cache.insert(base, (expires, models.clone()));
        Ok(models)
    }
}

/// Ends a request when dropped (Go: `end`).
pub(crate) struct Running<'a>(&'a Client);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        *self.0.active.lock().unwrap_or_else(PoisonError::into_inner) = false;
    }
}

/// How one attempt ended (Go: a `consumerError` or any other error).
enum Once {
    Consumer(ClientError),
    Failed(ClientError),
}

/// What the worker needs for one request.
struct Request {
    url: String,
    /// The bearer key, for a chat POST.
    key: Option<String>,
    payload: Option<String>,
}

/// The response line and the headers Go looks at.
struct Head {
    status: u16,
    retry_after: Option<String>,
    location: bool,
}

/// What the worker sends.
enum Msg {
    Head(Head),
    /// The request failed before a response.
    Failed,
    Data(Vec<u8>),
    /// The body ended, or failed to read.
    End(Option<io::Error>),
}

impl Request {
    /// Sends the request and forwards the response until the caller stops listening.
    fn run(self, agent: &Agent, tx: &SyncSender<Msg>) {
        let result = match (self.payload, self.key) {
            (Some(payload), Some(key)) => agent
                .post(&self.url)
                .header("Accept", "text/event-stream")
                .header("Authorization", &format!("Bearer {key}"))
                .header("Content-Type", "application/json")
                .send(payload),
            _ => agent
                .get(&self.url)
                .header("Accept", "application/json")
                .call(),
        };
        let Ok(response) = result else {
            let _ = tx.send(Msg::Failed);
            return;
        };
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let head = Head {
            status: response.status().as_u16(),
            retry_after: header("retry-after"),
            location: response
                .headers()
                .get("location")
                .is_some_and(|v| !v.is_empty()),
        };
        if tx.send(Msg::Head(head)).is_err() {
            return;
        }
        let mut reader = response.into_body().into_reader();
        let mut buf = vec![0; READ_SIZE];
        loop {
            let msg = match reader.read(&mut buf) {
                Ok(0) => Msg::End(None),
                Ok(n) => Msg::Data(buf[..n].to_vec()),
                Err(e) => Msg::End(Some(e)),
            };
            let last = matches!(msg, Msg::End(_));
            if tx.send(msg).is_err() || last {
                return;
            }
        }
    }
}

/// The caller's side of a request: the response body as a reader that stops when the
/// context is cancelled.
struct Pipe<'a> {
    rx: Receiver<Msg>,
    ctx: &'a Context,
    buf: Vec<u8>,
    pos: usize,
    ended: bool,
}

impl<'a> Pipe<'a> {
    fn new(rx: Receiver<Msg>, ctx: &'a Context) -> Self {
        Self {
            rx,
            ctx,
            buf: Vec::new(),
            pos: 0,
            ended: false,
        }
    }

    /// The next message, or `None` once the context is cancelled or the worker is gone.
    fn next(&mut self) -> Option<Msg> {
        loop {
            if self.ctx.is_cancelled() {
                return None;
            }
            match self.rx.recv_timeout(POLL) {
                Ok(msg) => return Some(msg),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    }
}

impl Read for Pipe<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos == self.buf.len() {
            if self.ended {
                return Ok(0);
            }
            match self.next() {
                Some(Msg::Data(data)) => {
                    self.buf = data;
                    self.pos = 0;
                }
                Some(Msg::End(None)) => {
                    self.ended = true;
                    return Ok(0);
                }
                Some(Msg::End(Some(e))) => return Err(e),
                Some(_) | None => return Err(io::Error::other("request stopped")),
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// The `message` of the `error` object of an error body (Go: `httpError`'s decoding).
/// Go matches the `error` key ignoring case, the last one in the body winning; with
/// several spellings this takes `error` itself, else the first (see `PORTING.md`).
fn error_body_message(raw: &[u8]) -> Option<String> {
    let Ok(Arg::Object(doc)) = decode(raw) else {
        return None;
    };
    let value = doc.get("error").or_else(|| {
        doc.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("error"))
            .map(|(_, v)| v)
    })?;
    let Arg::Object(inner) = value else {
        return None;
    };
    match inner.get("message") {
        Some(Arg::String(m)) => Some(m.clone()),
        _ => None,
    }
}

/// Go's `bearerPattern` (`(?i)Bearer[\s\x{0B}\x{85}\p{Z}]+[^\s\x{0B}\x{85}\p{Z}]+`)
/// replaced with `Bearer [redacted]`.
fn redact_bearer(message: &str) -> String {
    let is_space = |c: char| {
        matches!(
            c,
            '\t' | '\n'
                | '\u{c}'
                | '\r'
                | ' '
                | '\u{b}'
                | '\u{85}'
                | '\u{a0}'
                | '\u{1680}'
                | '\u{2000}'
                ..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
        )
    };
    let chars: Vec<char> = message.chars().collect();
    let mut out = String::with_capacity(message.len());
    let mut i = 0;
    while i < chars.len() {
        let word = chars.get(i..i + 6).is_some_and(|w| {
            w.iter()
                .zip("bearer".chars())
                .all(|(a, b)| a.to_ascii_lowercase() == b)
        });
        if word {
            let spaces = chars[i + 6..].iter().take_while(|c| is_space(**c)).count();
            let start = i + 6 + spaces;
            let token = chars[start..].iter().take_while(|c| !is_space(**c)).count();
            if spaces > 0 && token > 0 {
                out.push_str("Bearer [redacted]");
                i = start + token;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Go's `parseRetryAfter`: delay-seconds (any float; negative means 0; at most 30
/// seconds) or an HTTP date.
pub(crate) fn parse_retry_after(header: &str, now: SystemTime) -> Option<Duration> {
    let header = std::str::from_utf8(trim_space(header.as_bytes())).ok()?;
    if header.is_empty() {
        return None;
    }
    if let Some(f) = go_parse_float(header) {
        return Some(if f.is_nan() || f <= 0.0 {
            Duration::ZERO
        } else if f > MAX_RETRY_DELAY.as_secs_f64() {
            MAX_RETRY_DELAY
        } else {
            // Go's time.Duration(f * float64(time.Second)) truncates to nanoseconds.
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "0 < f <= 30, so the nanoseconds fit and are positive"
            )]
            Duration::from_nanos((f * 1e9) as u64)
        });
    }
    let secs = crate::app::httptime::parse_time(header)?;
    let at = if secs >= 0 {
        SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(secs.unsigned_abs()))?
    } else {
        SystemTime::UNIX_EPOCH.checked_sub(Duration::from_secs(secs.unsigned_abs()))?
    };
    Some(at.duration_since(now).unwrap_or(Duration::ZERO))
}

/// Go's `ParseSSE`: reads Server-Sent Events frames and calls `f` with each data
/// payload read as a JSON object. The stream must end with `[DONE]`; an event over
/// 2 MiB, invalid UTF-8 or JSON, a payload that isn't an object, or an error object
/// fails it.
///
/// # Errors
///
/// [`SseError`].
pub(crate) fn parse_sse(
    r: impl Read,
    f: &mut dyn FnMut(Args) -> Result<(), ClientError>,
) -> Result<(), SseError> {
    let mut br = BufReader::with_capacity(READ_SIZE, r);
    let mut data: Vec<String> = Vec::new();
    let mut size = 0usize;
    let bad = |m: &str| SseError::Bad(Error::new(m));
    loop {
        let Some(raw) = read_line(&mut br, MAX_SSE_EVENT - size)? else {
            return Err(bad("OpenRouter stream ended before [DONE]."));
        };
        size += raw.len();
        let Ok(text) = String::from_utf8(raw) else {
            return Err(bad("Invalid UTF-8 in OpenRouter stream."));
        };
        let line = text.trim_end_matches(['\r', '\n']);
        if !line.is_empty() {
            if let Some(value) = line.strip_prefix("data:") {
                data.push(value.strip_prefix(' ').unwrap_or(value).to_owned());
            }
            continue;
        }
        let payload = data.join("\n");
        data.clear();
        size = 0;
        if payload.is_empty() {
            continue;
        }
        if payload == "[DONE]" {
            return Ok(());
        }
        let Ok(value) = decode(payload.as_bytes()) else {
            return Err(bad("Invalid JSON in OpenRouter stream."));
        };
        let Arg::Object(obj) = value else {
            return Err(bad("Expected an object in OpenRouter stream."));
        };
        if let Some(err) = obj.get("error").filter(|e| truthy(Some(e))) {
            let message = match err {
                Arg::Object(m) => m
                    .get("message")
                    .map_or_else(|| "OpenRouter stream failed".to_owned(), py_str),
                other => py_str(other),
            };
            return Err(SseError::Bad(Error::new(message)));
        }
        f(obj).map_err(SseError::Consumer)?;
    }
}

/// Go's `readLine`: one line with its `\n`, `None` at the end with nothing read, or an
/// error once the event grows past `budget` bytes.
fn read_line(br: &mut impl BufRead, budget: usize) -> Result<Option<Vec<u8>>, SseError> {
    let mut line = Vec::new();
    loop {
        let buf = br.fill_buf().map_err(SseError::Io)?;
        if buf.is_empty() {
            return Ok((!line.is_empty()).then_some(line));
        }
        let (take, done) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (buf.len(), false),
        };
        line.extend_from_slice(&buf[..take]);
        br.consume(take);
        if line.len() > budget {
            return Err(SseError::Bad(Error::new(
                "OpenRouter SSE event exceeds 2 MiB.",
            )));
        }
        if done {
            return Ok(Some(line));
        }
    }
}

/// Catalogs by base URL: when each expires (`None`: never) and the filtered models.
type CatalogCache = BTreeMap<String, (Option<Instant>, Vec<Args>)>;

static CATALOG: Mutex<CatalogCache> = Mutex::new(BTreeMap::new());

fn cached_catalog(base: &str) -> Option<Vec<Args>> {
    let cache = CATALOG.lock().unwrap_or_else(PoisonError::into_inner);
    let (expires, models) = cache.get(base)?;
    expires
        .is_none_or(|at| Instant::now() < at)
        .then(|| models.clone())
}

/// Go's `ResetCatalogCache`: forgets every cached catalog (for tests).
pub fn reset_catalog_cache() {
    CATALOG
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
}

/// Go's `filterCatalog`: the first JSON value must be an object whose `data` is a
/// list; its models with a string `id` that support tools are kept.
fn filter_catalog(raw: &[u8]) -> Result<Vec<Args>, ClientError> {
    let Ok(Arg::Object(doc)) = decode_prefix(raw) else {
        return Err(fail(INVALID_CATALOG));
    };
    let Some(Arg::Array(data)) = doc.get("data") else {
        return Err(fail(INVALID_CATALOG));
    };
    Ok(data
        .iter()
        .filter_map(|item| match item {
            Arg::Object(m)
                if matches!(m.get("id"), Some(Arg::String(_)))
                    && supports_tools(m.get("supported_parameters")) =>
            {
                Some(m.clone())
            }
            _ => None,
        })
        .collect())
}

/// Go's `supportsTools`.
fn supports_tools(v: Option<&Arg>) -> bool {
    match v {
        Some(Arg::Array(params)) => params
            .iter()
            .any(|p| matches!(p, Arg::String(s) if s == "tools")),
        Some(Arg::String(s)) => s.contains("tools"),
        Some(Arg::Object(m)) => m.contains_key("tools"),
        _ => false,
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
