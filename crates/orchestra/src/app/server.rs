//! The HTTP server around [`App`](super::App): a 127.0.0.1 listener and Go's server
//! timeouts, on axum and tokio (Go's `ReserveListener`, `StartRuntime` and `Stop` in
//! `internal/app/launcher.go`).
//!
//! axum's `serve` has no header-read or idle timeout, so each connection's socket is
//! wrapped in [`TimedStream`], which copies Go's `http.Server` settings:
//! `ReadHeaderTimeout` 10 s (from the accept, or from the first byte of a later
//! request) and `IdleTimeout` 2 min (after a response, waiting for the next request).
//! While a handler runs there is no read deadline, as in Go (no `ReadTimeout`). A
//! connection that runs out of time is closed without a reply, as Go does.
//!
//! One case differs (see `docs/rust/PORTING.md`): when a client sends its next request
//! before the previous answer is out (pipelining) and that next request's head is still
//! incomplete, the bytes already read sit in hyper's buffer, where this wrapper can't
//! see them. The wait for the rest of that head then gets the 2-minute idle limit; Go
//! gives it 10 s from the end of the previous answer. Browsers don't pipeline.
//!
//! Once a connection is upgraded to a WebSocket (a `101` answer), it has no read
//! deadline at all, as in Go, which clears the deadlines when a connection is hijacked.
//!
//! [`Running::stop`] stops accepting, then closes the event streams with `TryAgainLater`
//! and waits up to 10 s for them (Go's `wsShutdownWait`), then closes the store.

use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::extract::connect_info::Connected;
use axum::serve::{IncomingStream, Listener};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::{Instant, Sleep};

use super::{App, Request};

/// Go's `ReadHeaderTimeout`.
pub const READ_HEADER_TIMEOUT: Duration = Duration::from_secs(10);

/// Go's `IdleTimeout`.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(120);

/// How long [`Running::stop`] waits for open requests (Go's shutdown context).
pub const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// A listener on a free 127.0.0.1 port (Go's `ReserveListener`). Never all
/// interfaces, never IPv6; on Windows with `SO_EXCLUSIVEADDRUSE`, as in Go.
///
/// # Errors
///
/// The socket, bind or listen error.
pub fn reserve_listener() -> io::Result<std::net::TcpListener> {
    orchestra_platform::net::reserve_loopback_listener()
}

/// How long [`App::close_streams`](super::App::close_streams) waits for event streams
/// at shutdown (Go's `wsShutdownWait`).
pub const STREAMS_SHUTDOWN_WAIT: Duration = Duration::from_secs(10);

/// The read deadlines of one server: Go's values, shorter in tests.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Timeouts {
    /// Go's `ReadHeaderTimeout`.
    pub(crate) header: Duration,
    /// Go's `IdleTimeout`.
    pub(crate) idle: Duration,
}

/// Go's `http.Server` settings in `internal/app/launcher.go`.
const GO_TIMEOUTS: Timeouts = Timeouts {
    header: READ_HEADER_TIMEOUT,
    idle: IDLE_TIMEOUT,
};

/// Where a connection is in its request cycle.
#[derive(Debug, Clone, Copy)]
enum Phase {
    /// Reading a request head; it must be complete by this time.
    Head(Instant),
    /// A handler is running: no read deadline.
    Busy,
    /// Waiting for the next request until this time.
    Idle(Instant),
    /// Upgraded to a WebSocket: no read deadline, ever (Go clears the deadlines when
    /// it hijacks the connection).
    Upgraded,
}

/// The shared phase of one connection: the socket reads it, the handler sets it.
#[derive(Clone, Debug)]
pub(crate) struct Conn {
    phase: Arc<Mutex<Phase>>,
    timeouts: Timeouts,
}

impl Conn {
    fn set(&self, phase: Phase) {
        *self.phase.lock().unwrap_or_else(PoisonError::into_inner) = phase;
    }

    fn get(&self) -> Phase {
        *self.phase.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The handler answered `101 Switching Protocols`.
    fn mark_upgraded(&self) {
        self.set(Phase::Upgraded);
    }

    /// The answer is out: wait for the next request, unless upgraded.
    fn idle(&self) {
        let mut phase = self.phase.lock().unwrap_or_else(PoisonError::into_inner);
        if !matches!(*phase, Phase::Upgraded) {
            *phase = Phase::Idle(Instant::now() + self.timeouts.idle);
        }
    }
}

/// Marks the connection busy until dropped, then idle (even if the client goes away
/// and the handler is cancelled), or leaves it upgraded.
struct BusyGuard(Conn);

impl BusyGuard {
    fn new(conn: Conn) -> Self {
        conn.set(Phase::Busy);
        Self(conn)
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.idle();
    }
}

/// A TCP connection with Go's read deadlines.
pub(crate) struct TimedStream {
    inner: TcpStream,
    conn: Conn,
    sleep: Pin<Box<Sleep>>,
}

impl TimedStream {
    fn new(inner: TcpStream, timeouts: Timeouts) -> Self {
        let deadline = Instant::now() + timeouts.header;
        Self {
            inner,
            conn: Conn {
                phase: Arc::new(Mutex::new(Phase::Head(deadline))),
                timeouts,
            },
            sleep: Box::pin(tokio::time::sleep_until(deadline)),
        }
    }
}

fn timed_out() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "read deadline passed")
}

impl AsyncRead for TimedStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let phase = self.conn.get();
        let before = buf.filled().len();
        let deadline = match phase {
            Phase::Head(at) | Phase::Idle(at) => Some(at),
            Phase::Busy | Phase::Upgraded => None,
        };
        if deadline.is_some_and(|at| Instant::now() >= at) {
            return Poll::Ready(Err(timed_out()));
        }
        let this = &mut *self;
        match Pin::new(&mut this.inner).poll_read(cx, buf) {
            Poll::Ready(Ok(())) => {
                if matches!(phase, Phase::Idle(_)) && buf.filled().len() > before {
                    // Go starts the header deadline once a new request's first bytes
                    // arrive.
                    let header = this.conn.timeouts.header;
                    this.conn.set(Phase::Head(Instant::now() + header));
                }
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(err)) => Poll::Ready(Err(err)),
            Poll::Pending => {
                let Some(at) = deadline else {
                    return Poll::Pending;
                };
                this.sleep.as_mut().reset(at);
                match this.sleep.as_mut().poll(cx) {
                    Poll::Ready(()) => Poll::Ready(Err(timed_out())),
                    Poll::Pending => Poll::Pending,
                }
            }
        }
    }
}

impl AsyncWrite for TimedStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// The listener axum serves from: every accepted socket gets Go's deadlines.
pub(crate) struct TimedListener(TcpListener, Timeouts);

impl Listener for TimedListener {
    type Io = TimedStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            match self.0.accept().await {
                Ok((stream, addr)) => {
                    // Go turns Nagle off on accepted TCP connections too.
                    let _ = stream.set_nodelay(true);
                    return (TimedStream::new(stream, self.1), addr);
                }
                // Out of descriptors and the like: wait as Go's server does, then retry.
                Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.0.local_addr()
    }
}

impl Connected<IncomingStream<'_, TimedListener>> for Conn {
    fn connect_info(stream: IncomingStream<'_, TimedListener>) -> Self {
        stream.io().conn.clone()
    }
}

/// A running server (Go's `Runtime`, for the parts ported so far). It owns its tokio
/// runtime; [`Running::stop`] ends both and closes the app.
pub struct Running {
    port: u16,
    app: App,
    runtime: Option<tokio::runtime::Runtime>,
    shutdown: Option<oneshot::Sender<()>>,
    done: Option<oneshot::Receiver<io::Result<()>>>,
}

/// Starts serving `app` on `listener`, which must be the 127.0.0.1 port the app was
/// built for.
///
/// # Errors
///
/// The runtime could not start, or the listener can't be used.
pub fn start(listener: std::net::TcpListener, app: App) -> io::Result<Running> {
    start_with(listener, app, GO_TIMEOUTS)
}

/// [`start`] with other read deadlines, for tests.
pub(crate) fn start_with(
    listener: std::net::TcpListener,
    app: App,
    timeouts: Timeouts,
) -> io::Result<Running> {
    let port = listener.local_addr()?.port();
    if port != app.port() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the listener's port is not the app's port",
        ));
    }
    listener.set_nonblocking(true)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_io()
        .enable_time()
        .thread_name("orchestra-app")
        .build()?;
    // Registered here, so a failure is start's error rather than a later one.
    let listener = {
        let _context = runtime.enter();
        TimedListener(TcpListener::from_std(listener)?, timeouts)
    };
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let (done_tx, done_rx) = oneshot::channel();
    let served = app.clone();
    runtime.spawn(async move {
        let result = async {
            let router = Router::new().fallback(
                move |ConnectInfo(conn): ConnectInfo<Conn>, req: axum::extract::Request| {
                    let app = served.clone();
                    async move { handle(app, conn, req).await }
                },
            );
            axum::serve(
                listener,
                router.into_make_service_with_connect_info::<Conn>(),
            )
            .with_graceful_shutdown(async {
                let _ = stop_rx.await;
            })
            .await
        }
        .await;
        let _ = done_tx.send(result);
    });
    Ok(Running {
        port,
        app,
        runtime: Some(runtime),
        shutdown: Some(stop_tx),
        done: Some(done_rx),
    })
}

async fn handle(app: App, conn: Conn, req: axum::extract::Request) -> axum::http::Response<Body> {
    let _busy = BusyGuard::new(conn.clone());
    let resp = app.handle(Request::from_http(req)).await;
    if resp.status == 101 {
        // Set before the guard drops, so the upgraded socket never gets a deadline.
        conn.mark_upgraded();
    }
    resp.into_http()
}

impl Running {
    /// The bound port.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The app being served.
    pub fn app(&self) -> &App {
        &self.app
    }

    /// Stops accepting, waits up to 5 s for open requests, closes the event streams
    /// with `TryAgainLater` and waits up to 10 s for them (Go's `Stop`, then `App.Close`),
    /// ends the runtime and closes the app's store. It blocks. Called from inside a
    /// tokio runtime, it can't wait: subscribers are dropped, open requests and streams
    /// are cut off at once and the runtime ends in the background.
    ///
    /// # Errors
    ///
    /// The server's error, or the store's close error.
    pub fn stop(mut self) -> io::Result<()> {
        self.stop_inner()
    }

    fn stop_inner(&mut self) -> io::Result<()> {
        let mut served = Ok(());
        // Whoever waits for an agent's models would hold up the wait for open requests.
        self.app.stop_asking();
        if let Some(runtime) = self.runtime.take() {
            if let Some(stop) = self.shutdown.take() {
                let _ = stop.send(());
            }
            if tokio::runtime::Handle::try_current().is_ok() {
                // Blocking inside a runtime would panic.
                runtime.shutdown_background();
            } else {
                if let Some(done) = self.done.take() {
                    served = runtime.block_on(async {
                        match tokio::time::timeout(SHUTDOWN_TIMEOUT, done).await {
                            Ok(Ok(result)) => result,
                            // Requests still open after the grace time are cut off.
                            Ok(Err(_)) | Err(_) => Ok(()),
                        }
                    });
                }
                runtime.block_on(self.app.close_streams());
                runtime.shutdown_timeout(Duration::from_secs(1));
            }
        }
        let closed = self
            .app
            .close()
            .map_err(|err| io::Error::other(err.to_string()));
        served.and(closed)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.stop_inner();
    }
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
