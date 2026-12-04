//! Stops a process tree and confirms that it is gone (Go: `internal/proctree`).

#[cfg(target_os = "linux")]
mod linux;
#[cfg(unix)]
pub mod unix;
#[cfg(windows)]
pub mod windows;

use std::error::Error;
use std::fmt;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::text::{go_duration, os_message};

/// How long callers normally wait for a tree to stop.
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// How long [`confirm`] waits between tries.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Some of the started processes may still be running. A kill request that succeeds is
/// not proof: callers must treat this as "something may still be running and writing
/// files" (Go: `proctree.ErrUnconfirmed`).
///
/// Only processes still in the Job Object (Windows) or process group (Linux and macOS)
/// they were started in can be seen. Children normally stay in both, but on Linux and
/// macOS a child can move itself to another group or session, and on Windows a system
/// service can start a process outside the job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unconfirmed {
    detail: Detail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Detail {
    /// Nothing went wrong that could be named, but the tree didn't go away in time.
    Within(Duration),
    /// Why it couldn't be confirmed, in Go's words.
    Because(String),
}

impl Unconfirmed {
    pub(crate) fn because(reason: impl Into<String>) -> Self {
        Self {
            detail: Detail::Because(reason.into()),
        }
    }
}

impl fmt::Display for Unconfirmed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("could not confirm that all started processes have stopped")?;
        match &self.detail {
            Detail::Within(timeout) => write!(f, " within {}", go_duration(*timeout)),
            Detail::Because(reason) => write!(f, ": {reason}"),
        }
    }
}

impl Error for Unconfirmed {}

/// One look at whether a tree has stopped.
#[derive(Debug)]
pub(crate) enum Check {
    /// Everything has stopped.
    Gone,
    /// Something is still running, with nothing wrong to report.
    NotYet,
    /// It couldn't be checked, or stopping it failed. Go's words, without the
    /// "could not confirm" part.
    Failed(String),
}

/// Calls `attempt` until it reports that the tree is gone, or `timeout` passes (Go:
/// `confirm`). It always tries at least once. Failures are retried, and the last one is
/// the reason given.
pub(crate) fn confirm(
    timeout: Duration,
    mut attempt: impl FnMut() -> Check,
) -> Result<(), Unconfirmed> {
    let deadline = Instant::now() + timeout;
    loop {
        let check = attempt();
        if matches!(check, Check::Gone) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(match check {
                Check::Failed(reason) => Unconfirmed::because(reason),
                Check::Gone | Check::NotYet => Unconfirmed {
                    detail: Detail::Within(timeout),
                },
            });
        }
        thread::sleep(POLL_INTERVAL);
    }
}

/// Runs `wait` (such as [`std::process::Child::wait`]) on another thread for at most
/// `timeout` (Go: `Reap`). Its result is ignored, because a failed exit still means that
/// the process ended. After a timeout, `wait` keeps running in the background.
///
/// # Errors
///
/// [`Unconfirmed`] if `wait` didn't return within `timeout`, or panicked, or no thread
/// could be started to run it.
pub fn reap<T, F>(wait: F, timeout: Duration) -> Result<(), Unconfirmed>
where
    F: FnOnce() -> T + Send + 'static,
{
    let (exited, on_exit) = mpsc::channel::<()>();
    thread::Builder::new()
        .spawn(move || {
            let _result = wait();
            // The receiver is gone only after a timeout, which has already been reported.
            let _sent = exited.send(());
        })
        .map_err(|err| {
            Unconfirmed::because(format!(
                "waiting for the main process: {}",
                os_message(&err)
            ))
        })?;
    match on_exit.recv_timeout(timeout) {
        Ok(()) => Ok(()),
        // The thread can only drop its sender without sending if `wait` panicked. Its
        // process may still be running, so that can't count as an exit.
        Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => {
            Err(Unconfirmed::because(format!(
                "the main process did not exit within {}",
                go_duration(timeout)
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Go: `TestConfirmRetriesUntilTheTreeIsGone`.
    #[test]
    fn confirm_retries_until_the_tree_is_gone() {
        let calls = Cell::new(0);
        let result = confirm(Duration::from_secs(5), || {
            calls.set(calls.get() + 1);
            if calls.get() == 3 {
                Check::Gone
            } else {
                Check::Failed("temporary".to_owned())
            }
        });
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(calls.get(), 3);
    }

    /// Go: `TestConfirmGivesUpAndKeepsTheCause`.
    #[test]
    fn confirm_gives_up_and_keeps_the_cause() {
        let err = confirm(Duration::from_millis(30), || {
            Check::Failed("access denied".to_owned())
        })
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            "could not confirm that all started processes have stopped: access denied"
        );
        let err = confirm(Duration::ZERO, || Check::NotYet).unwrap_err();
        assert_eq!(
            err.to_string(),
            "could not confirm that all started processes have stopped within 0s"
        );
    }

    /// Go: `TestReapIsBoundedAndIgnoresTheExitError`. A failed exit is still an exit.
    #[test]
    fn reap_is_bounded_and_ignores_the_exit_error() {
        let failed = reap(|| Err::<(), _>("exit status 1"), Duration::from_secs(5));
        assert!(failed.is_ok(), "{failed:?}");
        let (keep_blocking, block) = mpsc::channel::<()>();
        let err = reap(move || block.recv(), Duration::from_millis(30)).unwrap_err();
        assert_eq!(
            err.to_string(),
            "could not confirm that all started processes have stopped: \
             the main process did not exit within 30ms"
        );
        drop(keep_blocking);
    }
}
