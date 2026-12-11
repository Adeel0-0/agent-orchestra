//! Whether a player's processes stopped, and how long a cancelled turn may take (Go:
//! `internal/players/cleanup.go`).

use std::fmt;
use std::future::Future as _;
use std::pin::Pin;
use std::sync::{Mutex, PoisonError};
use std::task::Poll;
use std::time::Duration;

use tokio::sync::oneshot;

use super::Context;
use crate::runner::{UNCONFIRMED, Unconfirmed};

/// How long a cancelled send may take to return (Go: `SendStopTimeout`). It is longer
/// than the limits a player's own cleanup can add up to, so a player normally reports
/// its own, more exact error first.
pub const SEND_STOP_TIMEOUT: Duration = Duration::from_secs(45);

/// Why a turn's send returned an error.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SendError {
    /// The turn's context was cancelled (Go: `context.Canceled`).
    Cancelled,
    /// The send didn't return after it was cancelled, so its processes may still be
    /// running (Go: `ErrSendStuck`, which wraps `proctree.ErrUnconfirmed`).
    Stuck,
    /// The thread running the send ended without a result (a panic). Go's `safeSend`
    /// reports a panic as `panic: <value>`; the caller should catch it to say so.
    Lost,
    /// The send failed for another reason, in Go's words (Go: any other error from
    /// `Send`, or `panic: <value>` from the app's `safeSend`).
    Failed(String),
}

impl SendError {
    /// Whether this means processes may still be running (Go: `errors.Is(err,
    /// proctree.ErrUnconfirmed)`).
    #[must_use]
    pub fn is_unconfirmed(&self) -> bool {
        matches!(self, Self::Stuck)
    }
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("context canceled"),
            Self::Stuck => write!(
                f,
                "{UNCONFIRMED}: the agent did not stop after it was cancelled"
            ),
            Self::Lost => f.write_str("the agent's turn ended without a result"),
            Self::Failed(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for SendError {}

/// Waits for the result of a send running on another thread (Go: `AwaitSend`). Once
/// `ctx` is cancelled, the send has `limit` to return; after that the result is
/// [`SendError::Stuck`], and the caller must treat the turn's cleanup as failed.
///
/// # Errors
///
/// The send's own error, [`SendError::Stuck`], or [`SendError::Lost`] when the sending
/// side was dropped without a result.
pub async fn await_send(
    ctx: &Context,
    mut done: oneshot::Receiver<Result<(), SendError>>,
    limit: Duration,
) -> Result<(), SendError> {
    // A two-way select without tokio's `macros` feature.
    let mut cancelled = std::pin::pin!(ctx.cancelled());
    let first = std::future::poll_fn(|cx| {
        if let Poll::Ready(result) = Pin::new(&mut done).poll(cx) {
            return Poll::Ready(Some(result));
        }
        cancelled.as_mut().poll(cx).map(|()| None)
    })
    .await;
    if let Some(result) = first {
        return result.unwrap_or(Err(SendError::Lost));
    }
    match tokio::time::timeout(limit, done).await {
        Ok(result) => result.unwrap_or(Err(SendError::Lost)),
        Err(_) => Err(SendError::Stuck),
    }
}

/// Starts a thread (tests replace it to see what happens when the system can't).
pub(crate) type SpawnFn = fn(Box<dyn FnOnce() + Send>) -> std::io::Result<()>;

/// [`SpawnFn`] with a real thread.
pub(crate) fn spawn_thread(f: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    std::thread::Builder::new().spawn(f).map(drop)
}

/// Why a player's processes are not confirmed stopped (Go: `Cleanup`'s error).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CleanupError {
    /// Stopping a process could not be confirmed.
    Unconfirmed(Unconfirmed),
    /// Starting failed after the process may have run, in Go's words.
    Start(String),
    /// A tool command could not be confirmed stopped (OpenRouter's shell), in Go's
    /// words.
    Shell(String),
}

impl fmt::Display for CleanupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unconfirmed(err) => err.fmt(f),
            Self::Start(reason) | Self::Shell(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for CleanupError {}

/// A player's first cleanup failure (Go: `cleanupState`).
#[derive(Debug, Default)]
pub(crate) struct CleanupState {
    err: Mutex<Option<CleanupError>>,
}

impl CleanupState {
    /// Keeps a failed start only if something may still be running (Go: `recordStart`).
    /// After any other start error (such as a missing CLI), nothing is.
    pub(crate) fn record_start(&self, unconfirmed: Option<CleanupError>) {
        if let Some(err) = unconfirmed {
            self.keep(err);
        }
    }

    /// Keeps the result of stopping a process (Go: `recordStop`).
    pub(crate) fn record_stop(&self, result: Result<(), Unconfirmed>) {
        if let Err(err) = result {
            self.keep(CleanupError::Unconfirmed(err));
        }
    }

    fn keep(&self, err: CleanupError) {
        let mut kept = self.err.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.is_none() {
            *kept = Some(err);
        }
    }

    pub(crate) fn get(&self) -> Result<(), CleanupError> {
        match &*self.err.lock().unwrap_or_else(PoisonError::into_inner) {
            Some(err) => Err(err.clone()),
            None => Ok(()),
        }
    }
}
