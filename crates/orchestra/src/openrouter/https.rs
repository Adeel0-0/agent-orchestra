//! The HTTPS transport (Go: the `http.Client` that `Client.httpClient` builds), on
//! `ureq` with rustls and the operating system's certificate verifier.
//!
//! As in Go: redirects are never followed (the key is never sent to another host),
//! connecting, the TLS handshake, waiting for the response headers and every body read
//! that gets no bytes time out after 30 seconds, the proxy comes from `HTTPS_PROXY`,
//! `HTTP_PROXY` and `NO_PROXY` ([`proxy`]), and a 4xx or 5xx status is a response,
//! not an error.
//!
//! `ureq` calls block, so each request runs on a helper thread that hands the headers
//! and then the body, in chunks, to the caller through bounded channels. The caller
//! checks its context while it waits, so a cancelled context ends a wait for headers
//! or for body bytes within [`POLL`]. The helper thread notices at its next read (at
//! most the idle timeout later), and then drops the response, which closes the
//! connection.

mod proxy;

use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::thread;
use std::time::Duration;

use ureq::Agent;
use ureq::http::Uri;
use ureq::tls::{RootCerts, TlsConfig};

use self::proxy::{ProxyChoice, ProxyEnv};
use super::client::{HttpRequest, HttpResponse, Transport, TransportError};
use crate::players::Context;

/// Go: `Client.Timeout`'s default, used for every network wait.
pub const TIMEOUT: Duration = Duration::from_secs(30);
/// How often a waiting caller checks its context.
const POLL: Duration = Duration::from_millis(25);
/// The size of one body chunk handed to the caller.
const CHUNK: usize = 16 * 1024;
/// How many chunks may wait in the channel.
const CHUNKS_IN_FLIGHT: usize = 4;
/// Go's `http.Transport` limit on response headers (10 MiB).
const MAX_RESPONSE_HEADERS: usize = 10 << 20;
/// Go's User-Agent for HTTP/1.1.
const USER_AGENT: &str = "Go-http-client/1.1";

/// Sends requests to OpenRouter over HTTPS.
pub struct HttpsTransport {
    agent: Agent,
    proxies: ProxyEnv,
}

impl Default for HttpsTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpsTransport {
    /// A transport with Go's 30-second timeouts and the proxy from the environment.
    #[must_use]
    pub fn new() -> Self {
        Self::with_timeout(TIMEOUT)
    }

    /// A transport whose network waits are `timeout` (Go: setting `Client.Timeout`).
    #[must_use]
    pub fn with_timeout(timeout: Duration) -> Self {
        Self::build(timeout, ProxyEnv::from_env())
    }

    fn build(timeout: Duration, proxies: ProxyEnv) -> Self {
        let tls = TlsConfig::builder()
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let wait = Some(timeout);
        let config = Agent::config_builder()
            .tls_config(tls)
            // Never follow a redirect; the 3xx response comes back and is refused below.
            .max_redirects(0)
            .http_status_as_error(false)
            // The proxy is chosen per request, by Go's rules.
            .proxy(None)
            .user_agent(USER_AGENT)
            .max_response_header_size(MAX_RESPONSE_HEADERS)
            .timeout_global(None)
            .timeout_resolve(wait)
            .timeout_connect(wait)
            .timeout_send_request(wait)
            .timeout_per_write(wait)
            .timeout_recv_response(wait)
            .timeout_per_read(wait)
            .build();
        Self {
            agent: Agent::new_with_config(config),
            proxies,
        }
    }

    /// Sends `request` and returns the status, headers and body (blocking).
    fn call(
        agent: &Agent,
        proxy: Option<ureq::Proxy>,
        request: HttpRequest,
    ) -> Result<ureq::http::Response<ureq::Body>, TransportError> {
        let HttpRequest {
            method,
            url,
            accept,
            authorization,
            body,
        } = request;
        let result = match (method, body) {
            ("POST", body) => {
                let mut builder = agent.post(&url).header("Accept", accept);
                if let Some(value) = &authorization {
                    builder = builder.header("Authorization", value);
                }
                let builder = builder
                    .header("Content-Type", "application/json")
                    .config()
                    .proxy(proxy)
                    .build();
                builder.send(body.unwrap_or_default())
            }
            ("GET", None) => {
                let mut builder = agent.get(&url).header("Accept", accept);
                if let Some(value) = &authorization {
                    builder = builder.header("Authorization", value);
                }
                builder.config().proxy(proxy).build().call()
            }
            _ => return Err(TransportError::Network),
        };
        result.map_err(|_| TransportError::Network)
    }
}

/// The scheme, host (without brackets) and port (empty for the default) of `url`.
pub(super) fn target(url: &str) -> Option<(String, String, String)> {
    let uri: Uri = url.parse().ok()?;
    let scheme = uri.scheme_str()?.to_ascii_lowercase();
    let host = uri.host()?;
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    let port = uri
        .port()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_default();
    Some((scheme, host.to_owned(), port))
}

/// What the helper thread reports once the headers arrived.
struct Head {
    status: u16,
    retry_after: String,
    redirect: bool,
}

impl Transport for HttpsTransport {
    fn open(&self, ctx: &Context, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        if ctx.is_cancelled() {
            return Err(TransportError::Network);
        }
        let (scheme, host, port) = target(&request.url).ok_or(TransportError::Network)?;
        let proxy = match self.proxies.choose(&scheme, &host, &port) {
            ProxyChoice::Direct => None,
            // A proxy value ureq can't use fails the request. Go fails it too when it
            // can read the value but not use it, and connects directly when it can't
            // read it at all (see PORTING.md).
            ProxyChoice::Via(url) => {
                Some(ureq::Proxy::new(&url).map_err(|_| TransportError::Network)?)
            }
            ProxyChoice::RefusedInCgi => return Err(TransportError::Network),
        };
        let (head_tx, head_rx) = sync_channel(1);
        let (body_tx, body_rx) = sync_channel(CHUNKS_IN_FLIGHT);
        let agent = self.agent.clone();
        let abandoned = Arc::new(AtomicBool::new(false));
        let helper = Helper {
            head: head_tx,
            body: body_tx,
            abandoned: Arc::clone(&abandoned),
        };
        thread::Builder::new()
            .name("openrouter-https".to_owned())
            .spawn(move || fetch(&agent, proxy, request, &helper))
            .map_err(|_| TransportError::Network)?;
        let head = loop {
            match head_rx.recv_timeout(POLL) {
                Ok(head) => break head?,
                Err(RecvTimeoutError::Timeout) if ctx.is_cancelled() => {
                    abandoned.store(true, Ordering::SeqCst);
                    return Err(TransportError::Network);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(TransportError::Network),
            }
        };
        if head.redirect {
            return Err(TransportError::Redirect);
        }
        Ok(HttpResponse {
            status: head.status,
            retry_after: head.retry_after,
            body: Box::new(ChannelBody {
                chunks: body_rx,
                ctx: ctx.clone(),
                pending: Vec::new(),
                at: 0,
                done: false,
                failed: false,
                abandoned,
            }),
        })
    }
}

/// The helper thread's ends of the channels, and the flag the caller sets once it
/// stops listening (a cancel, or the body dropped).
struct Helper {
    head: SyncSender<Result<Head, TransportError>>,
    body: SyncSender<io::Result<Vec<u8>>>,
    abandoned: Arc<AtomicBool>,
}

impl Helper {
    fn abandoned(&self) -> bool {
        self.abandoned.load(Ordering::SeqCst)
    }
}

/// The helper thread: sends the request, reports the headers, then streams the body
/// until it ends, fails, or the caller stops listening. A request the caller already
/// gave up on is not sent, and the body stops before the next read.
fn fetch(agent: &Agent, proxy: Option<ureq::Proxy>, request: HttpRequest, helper: &Helper) {
    if helper.abandoned() {
        return;
    }
    let response = match HttpsTransport::call(agent, proxy, request) {
        Ok(response) => response,
        Err(err) => {
            let _ = helper.head.send(Err(err));
            return;
        }
    };
    let (parts, body) = response.into_parts();
    let header = |name: &str| {
        parts
            .headers
            .get(name)
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
            .unwrap_or_default()
    };
    // Go follows (and so refuses) only these statuses, and only with a Location.
    let redirect = matches!(parts.status.as_u16(), 301 | 302 | 303 | 307 | 308)
        && !header("Location").is_empty();
    let head = Head {
        status: parts.status.as_u16(),
        retry_after: header("Retry-After"),
        redirect,
    };
    if helper.head.send(Ok(head)).is_err() || redirect {
        return;
    }
    let mut reader = body.into_reader();
    let mut buf = vec![0; CHUNK];
    loop {
        if helper.abandoned() {
            return;
        }
        let message = match reader.read(&mut buf) {
            Ok(n) => Ok(buf[..n].to_vec()),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => Err(err),
        };
        let last = !matches!(&message, Ok(chunk) if !chunk.is_empty());
        if helper.body.send(message).is_err() || last {
            return;
        }
    }
}

/// The body as the caller reads it: chunks from the helper thread. An empty chunk is
/// the end. A read error, a lost helper thread or a cancelled context is an error,
/// and every later read fails too, so a failure never looks like the end.
struct ChannelBody {
    chunks: Receiver<io::Result<Vec<u8>>>,
    ctx: Context,
    pending: Vec<u8>,
    at: usize,
    done: bool,
    failed: bool,
    abandoned: Arc<AtomicBool>,
}

impl Drop for ChannelBody {
    fn drop(&mut self) {
        self.abandoned.store(true, Ordering::SeqCst);
    }
}

impl Read for ChannelBody {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        while self.at == self.pending.len() {
            if self.failed {
                return Err(io::Error::other("the response body failed"));
            }
            if self.done {
                return Ok(0);
            }
            let err = match self.chunks.recv_timeout(POLL) {
                Ok(Ok(chunk)) => {
                    self.done = chunk.is_empty();
                    self.pending = chunk;
                    self.at = 0;
                    continue;
                }
                Ok(Err(err)) => err,
                Err(RecvTimeoutError::Timeout) if self.ctx.is_cancelled() => {
                    self.abandoned.store(true, Ordering::SeqCst);
                    io::Error::other("request cancelled")
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => io::Error::other("connection lost"),
            };
            self.failed = true;
            return Err(err);
        }
        let n = buf.len().min(self.pending.len() - self.at);
        buf[..n].copy_from_slice(&self.pending[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

#[cfg(test)]
#[path = "https_tests.rs"]
mod tests;
