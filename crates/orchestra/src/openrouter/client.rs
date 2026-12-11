//! The OpenRouter client (Go: `internal/openrouter/client.go`): chat requests streamed
//! as Server-Sent Events, the model catalog, error texts, redaction and retries.
//!
//! The HTTPS part is a [`Transport`]. The app has none yet: the HTTP crate it needs
//! waits for the owner's approval (see `docs/rust/PORTING.md`), so only tests drive
//! this client, through a fake transport.

use std::collections::HashMap;
use std::fmt;
use std::io::{self, BufRead, BufReader, Read};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use super::json::{Object, go_marshal, py_str, truthy};
use super::retry_after::parse_retry_after;
use crate::players::Context;
use crate::tools::{self, Arg};

/// OpenRouter's public API (Go: `DefaultBaseURL`).
pub const DEFAULT_BASE_URL: &str = "https://openrouter.ai/api/v1";

/// The largest Server-Sent Event read (Go: `maxSSEEvent`).
pub const MAX_SSE_EVENT: usize = 2 * 1024 * 1024;
const MAX_CATALOG: usize = 8 * 1024 * 1024;
const MAX_ERROR_BODY: usize = 64 * 1024;
/// The longest wait before a retry (Go: `maxRetryDelay`).
pub const MAX_RETRY_DELAY: Duration = Duration::from_secs(30);
const ATTEMPTS: u32 = 3;
const CATALOG_ENTRIES: usize = 32;
const NETWORK_FAILED: &str = "OpenRouter stream failed (network or decoding error).";

/// An OpenRouter failure (Go: `Error`): the HTTP status (0 if none) and the server's
/// Retry-After when it sent one. The message never holds the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    /// What the user sees.
    pub message: String,
    /// The HTTP status, or 0.
    pub status: u16,
    /// The server's Retry-After.
    pub retry_after: Option<Duration>,
}

impl Error {
    /// An error without a status (Go: `newError`).
    pub fn new(message: impl Into<String>) -> Self {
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

/// Why a request gave no result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientError {
    /// The context was cancelled (Go: `ctx.Err()`).
    Cancelled,
    /// OpenRouter, the network or the keyring failed (Go: `*Error` and
    /// `*CredentialError`).
    Failed(Error),
}

impl ClientError {
    /// A failure without a status.
    pub fn failed(message: impl Into<String>) -> Self {
        Self::Failed(Error::new(message))
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("context canceled"),
            Self::Failed(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for ClientError {}

/// One HTTPS request. Its `Debug` hides the Authorization header.
pub struct HttpRequest {
    /// `GET` or `POST`.
    pub method: &'static str,
    /// The full URL.
    pub url: String,
    /// The Accept header.
    pub accept: &'static str,
    /// `Bearer <key>` for chat requests; the catalog sends none.
    pub authorization: Option<String>,
    /// The JSON body of a chat request (sent with `Content-Type: application/json`).
    pub body: Option<Vec<u8>>,
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("accept", &self.accept)
            .field(
                "authorization",
                &self.authorization.as_ref().map(|_| "[redacted]"),
            )
            .field("body", &self.body.as_ref().map(Vec::len))
            .finish()
    }
}

/// A response whose headers have arrived.
pub struct HttpResponse {
    /// The status code.
    pub status: u16,
    /// The first Retry-After header, or empty.
    pub retry_after: String,
    /// The body.
    pub body: Box<dyn Read + Send>,
}

/// Why no response arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportError {
    /// The server answered with a redirect, which is never followed so the key is
    /// never sent to another host.
    Redirect,
    /// Anything else: the connection, TLS, a timeout or a cancelled context.
    Network,
}

/// Sends requests (Go: the `http.Client` the client builds). A transport must refuse
/// redirects, time out connecting, the TLS handshake, waiting for headers and every
/// body read that gets no bytes for 30 seconds (Go: `Client.Timeout`), and end body
/// reads promptly with an error once `ctx` is cancelled.
pub trait Transport: Send + Sync {
    /// Sends `request` and returns once the response headers arrived.
    ///
    /// # Errors
    ///
    /// [`TransportError`] when no response arrived.
    fn open(&self, ctx: &Context, request: HttpRequest) -> Result<HttpResponse, TransportError>;
}

/// Reads the key on first use (Go: `GetKey`): `None` when none is saved, or the
/// keyring's error text.
pub type KeySource = Arc<dyn Fn() -> Result<Option<String>, String> + Send + Sync>;

enum KeyState {
    Unread(KeySource),
    Known(String),
}

/// Talks to OpenRouter with SSE streaming (Go: `Client`). Transient HTTP failures (429,
/// 5xx) are retried only before the first streamed chunk.
pub struct Client {
    /// The API's base URL.
    pub base_url: String,
    /// The first retry's wait; each later one doubles it.
    pub retry_backoff: Duration,
    /// How long the catalog is cached.
    pub catalog_ttl: Duration,
    transport: Arc<dyn Transport>,
    key: Mutex<KeyState>,
    active: Mutex<bool>,
}

impl Client {
    /// A client that reads the key from the OS keyring when a chat request first needs
    /// it (Go: `NewClient`). The catalog needs no key.
    #[must_use]
    pub fn new(transport: Arc<dyn Transport>) -> Self {
        Self::with_key_source(
            transport,
            Arc::new(|| orchestra_platform::keys::get_key().map_err(|err| err.to_string())),
        )
    }

    /// A client that reads its key from `source` on first use.
    #[must_use]
    pub fn with_key_source(transport: Arc<dyn Transport>, source: KeySource) -> Self {
        Self {
            base_url: DEFAULT_BASE_URL.to_owned(),
            retry_backoff: Duration::from_millis(500),
            catalog_ttl: Duration::from_secs(5 * 60),
            transport,
            key: Mutex::new(KeyState::Unread(source)),
            active: Mutex::new(false),
        }
    }

    /// A client using `key` instead of the keyring (Go: `NewClientWithKey`).
    #[must_use]
    pub fn with_key(transport: Arc<dyn Transport>, key: &str) -> Self {
        let client = Self::with_key_source(transport, Arc::new(|| Ok(None)));
        *client.key.lock().unwrap_or_else(PoisonError::into_inner) =
            KeyState::Known(key.to_owned());
        client
    }

    fn base(&self) -> &str {
        self.base_url.trim_end_matches('/')
    }

    /// Removes the key and any Bearer credential, replaces characters that aren't
    /// printable and keeps at most 500 characters (Go: `redact`).
    pub fn redact(&self, message: &str) -> String {
        let key = match &*self.key.lock().unwrap_or_else(PoisonError::into_inner) {
            KeyState::Known(key) => key.clone(),
            KeyState::Unread(_) => String::new(),
        };
        let mut text = if key.is_empty() {
            message.to_owned()
        } else {
            message.replace(&key, "[redacted]")
        };
        text = redact_bearer(&text);
        text.chars()
            .map(|c| if is_print(c) { c } else { ' ' })
            .take(500)
            .collect()
    }

    fn get_key(&self) -> Result<String, ClientError> {
        let mut state = self.key.lock().unwrap_or_else(PoisonError::into_inner);
        if let KeyState::Unread(source) = &*state {
            let key = source().map_err(ClientError::failed)?.unwrap_or_default();
            *state = KeyState::Known(key);
        }
        match &*state {
            KeyState::Known(key) if !key.is_empty() => Ok(key.clone()),
            _ => Err(ClientError::failed(
                "OpenRouter API key is missing. Run: orchestra openrouter-key",
            )),
        }
    }

    fn begin(&self) -> Result<Active<'_>, ClientError> {
        let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        if *active {
            return Err(ClientError::failed("A request is already running."));
        }
        *active = true;
        Ok(Active(&self.active))
    }

    /// Sends one request; a body makes it an authenticated chat POST (Go: `open`).
    fn open(
        &self,
        ctx: &Context,
        endpoint: &str,
        body: Option<&Object>,
        key: &str,
    ) -> Result<Box<dyn Read + Send>, ClientError> {
        let mut request = HttpRequest {
            method: "GET",
            url: format!("{}{endpoint}", self.base()),
            accept: "application/json",
            authorization: None,
            body: None,
        };
        if let Some(body) = body {
            let raw = go_marshal(&Arg::Object(body.clone()))
                .ok_or_else(|| ClientError::failed("Cannot encode the OpenRouter request."))?;
            request.method = "POST";
            request.accept = "text/event-stream";
            request.authorization = Some(format!("Bearer {key}"));
            request.body = Some(raw.into_bytes());
        }
        let response = match self.transport.open(ctx, request) {
            Ok(response) => response,
            Err(_) if ctx.is_cancelled() => return Err(ClientError::Cancelled),
            Err(TransportError::Redirect) => {
                return Err(ClientError::failed("OpenRouter redirect refused."));
            }
            Err(TransportError::Network) => {
                return Err(ClientError::failed(
                    "Cannot connect to OpenRouter (network error or timeout).",
                ));
            }
        };
        if !(200..=299).contains(&response.status) {
            return Err(ClientError::Failed(
                self.http_error(response, SystemTime::now()),
            ));
        }
        Ok(response.body)
    }

    /// Go's `httpError`.
    fn http_error(&self, response: HttpResponse, now: SystemTime) -> Error {
        let mut message = "Check credentials, credit, model access or rate limits.".to_owned();
        let mut raw = Vec::new();
        let read = response
            .body
            .take(MAX_ERROR_BODY as u64 + 1)
            .read_to_end(&mut raw);
        if read.is_ok()
            && raw.len() <= MAX_ERROR_BODY
            && let Some(text) = error_body_message(&raw)
        {
            message = self.redact(&text);
        }
        Error {
            message: format!("OpenRouter HTTP {}: {message}", response.status),
            status: response.status,
            retry_after: parse_retry_after(&response.retry_after, now),
        }
    }

    /// Posts `body` to `/chat/completions` with streaming and usage on, and calls `f`
    /// for every chunk on this thread (Go: `Stream`). A transient HTTP error is retried
    /// (at most three attempts, Retry-After or doubling waits capped at 30 seconds)
    /// only if no chunk was delivered. An error from `f` is returned unchanged.
    ///
    /// # Errors
    ///
    /// [`ClientError::Cancelled`] once `ctx` is cancelled, also during a wait;
    /// otherwise Go's error texts.
    pub fn stream(
        &self,
        ctx: &Context,
        body: &Object,
        f: &mut dyn FnMut(Object) -> Result<(), ClientError>,
    ) -> Result<(), ClientError> {
        let _active = self.begin()?;
        let key = self.get_key()?;
        let mut payload = body.clone();
        payload.insert("stream".to_owned(), Arg::Bool(true));
        payload.insert(
            "stream_options".to_owned(),
            Arg::Object(Object::from([(
                "include_usage".to_owned(),
                Arg::Bool(true),
            )])),
        );
        for attempt in 0..ATTEMPTS {
            let mut streamed = false;
            let outcome = self.stream_once(ctx, &payload, &key, &mut |chunk| {
                streamed = true;
                f(chunk)
            });
            let err = match outcome {
                Ok(()) => return Ok(()),
                Err(Once::Consumer(err)) => return Err(err),
                Err(Once::Failed(err)) => err,
            };
            if ctx.is_cancelled() {
                return Err(ClientError::Cancelled);
            }
            let ClientError::Failed(failure) = &err else {
                return Err(err);
            };
            let transient = failure.status == 429 || (500..600).contains(&failure.status);
            if streamed || attempt == ATTEMPTS - 1 || !transient {
                return Err(err);
            }
            let delay = failure
                .retry_after
                .unwrap_or_else(|| self.retry_backoff.saturating_mul(1 << attempt))
                .min(MAX_RETRY_DELAY);
            if ctx.wait_timeout(delay) {
                return Err(ClientError::Cancelled);
            }
        }
        Err(ClientError::failed(NETWORK_FAILED))
    }

    fn stream_once(
        &self,
        ctx: &Context,
        payload: &Object,
        key: &str,
        f: &mut dyn FnMut(Object) -> Result<(), ClientError>,
    ) -> Result<(), Once> {
        let body = self
            .open(ctx, "/chat/completions", Some(payload), key)
            .map_err(|err| Once::Failed(self.redact_err(err)))?;
        match parse_sse(body, f) {
            Ok(()) => Ok(()),
            Err(SseError::Consumer(err)) => Err(Once::Consumer(err)),
            Err(_) if ctx.is_cancelled() => Err(Once::Failed(ClientError::Cancelled)),
            Err(SseError::Stream(err)) => {
                Err(Once::Failed(self.redact_err(ClientError::Failed(err))))
            }
            Err(SseError::Read(_)) => Err(Once::Failed(ClientError::failed(NETWORK_FAILED))),
        }
    }

    /// Applies [`Client::redact`] to OpenRouter errors (Go: `redactErr`).
    fn redact_err(&self, err: ClientError) -> ClientError {
        match err {
            ClientError::Failed(failure) => ClientError::Failed(Error {
                message: self.redact(&failure.message),
                ..failure
            }),
            ClientError::Cancelled => ClientError::Cancelled,
        }
    }

    /// The public catalog filtered to models that advertise tool support (Go:
    /// `Models`). It needs no key and is cached process-wide per base URL.
    ///
    /// # Errors
    ///
    /// [`ClientError::Cancelled`] or Go's error texts.
    pub fn models(&self, ctx: &Context) -> Result<Vec<Object>, ClientError> {
        let base = self.base().to_owned();
        let cached = catalog()
            .get(&base)
            .filter(|entry| Instant::now() < entry.expires)
            .map(|entry| entry.raw.clone());
        if let Some(raw) = cached {
            return decode_models(&raw);
        }
        let _active = self.begin()?;
        let body = self
            .open(ctx, "/models", None, "")
            .map_err(|err| self.redact_err(err))?;
        let mut raw = Vec::new();
        if body
            .take(MAX_CATALOG as u64 + 1)
            .read_to_end(&mut raw)
            .is_err()
        {
            if ctx.is_cancelled() {
                return Err(ClientError::Cancelled);
            }
            return Err(ClientError::failed(NETWORK_FAILED));
        }
        if raw.len() > MAX_CATALOG {
            return Err(ClientError::failed("Model catalog is too large."));
        }
        let models = filter_catalog(&raw)?;
        let filtered = go_marshal(&Arg::Array(models))
            .ok_or_else(|| ClientError::failed("Invalid OpenRouter model catalog."))?;
        let mut cache = catalog();
        if cache.len() >= CATALOG_ENTRIES {
            cache.clear();
        }
        let expires = crate::runner::later(Instant::now(), self.catalog_ttl);
        cache.insert(
            base,
            CatalogEntry {
                expires,
                raw: filtered.clone(),
            },
        );
        drop(cache);
        decode_models(&filtered)
    }
}

/// Marks a request as running; dropping it ends the request (Go: `end`).
struct Active<'a>(&'a Mutex<bool>);

impl Drop for Active<'_> {
    fn drop(&mut self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = false;
    }
}

enum Once {
    Consumer(ClientError),
    Failed(ClientError),
}

/// The `error.message` of an HTTP error body, as Go reads it into
/// `struct{ Error json.RawMessage }` and then a map: the body must be one JSON value,
/// an object (or `null`), whose `error` member (matched without regard to ASCII case)
/// is an object with a string `message`.
fn error_body_message(raw: &[u8]) -> Option<String> {
    let Arg::Object(doc) = tools::decode(raw).ok()? else {
        return None;
    };
    let mut matching = doc
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case("error"));
    let (_, inner) = matching.next()?;
    if matching.next().is_some() {
        // Go keeps the last of these in document order, which isn't known here; see
        // docs/rust/PORTING.md.
        return None;
    }
    match inner {
        Arg::Object(inner) => match inner.get("message") {
            Some(Arg::String(message)) => Some(message.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// Go's `bearerPattern` replacement: `Bearer`, in any ASCII case, then white space,
/// then a run of other characters, becomes `Bearer [redacted]`.
fn redact_bearer(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(end) = bearer_match(rest) {
            out.push_str("Bearer [redacted]");
            rest = &rest[end..];
            continue;
        }
        let mut chars = rest.chars();
        if let Some(c) = chars.next() {
            out.push(c);
        }
        rest = chars.as_str();
    }
    out
}

/// The length of a credential match at the start of `text`.
fn bearer_match(text: &str) -> Option<usize> {
    let word = text.get(..6)?;
    if !word.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let after = &text[6..];
    let spaces = after.len() - after.trim_start_matches(char::is_whitespace).len();
    if spaces == 0 {
        return None;
    }
    let token = &after[spaces..];
    let rest = token.trim_start_matches(|c: char| !c.is_whitespace());
    let taken = token.len() - rest.len();
    (taken > 0).then_some(6 + spaces + taken)
}

/// Go's `unicode.IsPrint`: letters, marks, numbers, punctuation, symbols and the ASCII
/// space. Unassigned code points count as printable here (see `docs/rust/PORTING.md`).
fn is_print(c: char) -> bool {
    if c == ' ' {
        return true;
    }
    if c.is_control() || c.is_whitespace() {
        return false;
    }
    let n = u32::from(c);
    !(is_format(n) || is_private_use(n) || is_noncharacter(n))
}

/// Unicode's format characters (Cf).
fn is_format(n: u32) -> bool {
    matches!(
        n,
        0xAD | 0x600..=0x605
            | 0x61C
            | 0x6DD
            | 0x70F
            | 0x890..=0x891
            | 0x8E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}

fn is_private_use(n: u32) -> bool {
    matches!(n, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x10_0000..=0x10_FFFD)
}

fn is_noncharacter(n: u32) -> bool {
    (0xFDD0..=0xFDEF).contains(&n) || n & 0xFFFE == 0xFFFE
}

/// Why [`parse_sse`] stopped.
#[derive(Debug)]
pub enum SseError<E> {
    /// The stream broke a rule, in Go's words.
    Stream(Error),
    /// Reading failed.
    Read(io::Error),
    /// The callback's error.
    Consumer(E),
}

/// Reads Server-Sent Events frames and calls `f` with each data payload, parsed as a
/// JSON object (Go: `ParseSSE`). The stream must end with the `[DONE]` sentinel; an
/// event over 2 MiB, invalid UTF-8 or JSON, a payload that isn't an object or an
/// error object fails it.
///
/// # Errors
///
/// [`SseError`].
pub fn parse_sse<R: Read, E>(
    reader: R,
    mut f: impl FnMut(Object) -> Result<(), E>,
) -> Result<(), SseError<E>> {
    let mut reader = BufReader::with_capacity(64 * 1024, reader);
    let mut data: Vec<String> = Vec::new();
    let mut size = 0;
    loop {
        let Some(raw) = read_line(&mut reader, MAX_SSE_EVENT - size)? else {
            return Err(SseError::Stream(Error::new(
                "OpenRouter stream ended before [DONE].",
            )));
        };
        size += raw.len();
        let Ok(text) = String::from_utf8(raw) else {
            return Err(SseError::Stream(Error::new(
                "Invalid UTF-8 in OpenRouter stream.",
            )));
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
        let Ok(value) = tools::decode(payload.as_bytes()) else {
            return Err(SseError::Stream(Error::new(
                "Invalid JSON in OpenRouter stream.",
            )));
        };
        let Arg::Object(object) = value else {
            return Err(SseError::Stream(Error::new(
                "Expected an object in OpenRouter stream.",
            )));
        };
        if truthy(object.get("error")) {
            let message = match object.get("error") {
                Some(Arg::Object(inner)) => inner
                    .get("message")
                    .map_or_else(|| "OpenRouter stream failed".to_owned(), py_str),
                Some(other) => py_str(other),
                None => String::new(),
            };
            return Err(SseError::Stream(Error::new(message)));
        }
        f(object).map_err(SseError::Consumer)?;
    }
}

/// One line with its `\n`, `None` at the end with nothing read, or an error once the
/// event grows past `budget` bytes (Go: `readLine`).
fn read_line<R: Read, E>(
    reader: &mut BufReader<R>,
    budget: usize,
) -> Result<Option<Vec<u8>>, SseError<E>> {
    let mut line = Vec::new();
    loop {
        let buf = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(SseError::Read(err)),
        };
        if buf.is_empty() {
            return Ok((!line.is_empty()).then_some(line));
        }
        let (taken, done) = match buf.iter().position(|b| *b == b'\n') {
            Some(at) => (at + 1, true),
            None => (buf.len(), false),
        };
        line.extend_from_slice(&buf[..taken]);
        reader.consume(taken);
        if line.len() > budget {
            return Err(SseError::Stream(Error::new(
                "OpenRouter SSE event exceeds 2 MiB.",
            )));
        }
        if done {
            return Ok(Some(line));
        }
    }
}

struct CatalogEntry {
    expires: Instant,
    raw: String,
}

static CATALOG: LazyLock<Mutex<HashMap<String, CatalogEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn catalog() -> std::sync::MutexGuard<'static, HashMap<String, CatalogEntry>> {
    CATALOG.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Forgets cached catalogs (Go: `ResetCatalogCache`, for tests).
pub fn reset_catalog_cache() {
    catalog().clear();
}

/// Go's `filterCatalog`: the first JSON value must be an object whose `data` is a
/// list; its objects with a string `id` that support tools are kept.
fn filter_catalog(raw: &[u8]) -> Result<Vec<Arg>, ClientError> {
    let invalid = || ClientError::failed("Invalid OpenRouter model catalog.");
    let Ok((Arg::Object(mut doc), _)) = tools::decode_prefix(raw) else {
        return Err(invalid());
    };
    let Some(Arg::Array(data)) = doc.remove("data") else {
        return Err(invalid());
    };
    Ok(data
        .into_iter()
        .filter(|item| match item {
            Arg::Object(m) => {
                matches!(m.get("id"), Some(Arg::String(_)))
                    && supports_tools(m.get("supported_parameters"))
            }
            _ => false,
        })
        .collect())
}

/// Go's `supportsTools`.
fn supports_tools(v: Option<&Arg>) -> bool {
    match v {
        Some(Arg::Array(params)) => params
            .iter()
            .any(|p| matches!(p, Arg::String(s) if s == "tools")),
        Some(Arg::String(params)) => params.contains("tools"),
        Some(Arg::Object(params)) => params.contains_key("tools"),
        _ => false,
    }
}

/// Go's `decodeModels`.
fn decode_models(raw: &str) -> Result<Vec<Object>, ClientError> {
    let invalid = || ClientError::failed("Invalid OpenRouter model catalog.");
    let Ok((Arg::Array(items), _)) = tools::decode_prefix(raw.as_bytes()) else {
        return Err(invalid());
    };
    items
        .into_iter()
        .map(|item| match item {
            Arg::Object(m) => Ok(m),
            Arg::Null => Ok(Object::new()),
            _ => Err(invalid()),
        })
        .collect()
}

#[cfg(test)]
#[path = "client_tests.rs"]
pub(crate) mod tests;
