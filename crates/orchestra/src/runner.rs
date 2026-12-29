//! Runs pipeline commands and agent CLIs (Go: `internal/runner`).
//!
//! [`Runner::run`] runs a command to the end with a time limit that kills the whole
//! process tree, so `cmd.exe -> npm -> node` dies together. [`start_stream`] starts an
//! agent CLI whose output is read line by line as it is printed. Each command runs in
//! its own process group (a Job Object on Windows; see `orchestra_platform::process`).
//!
//! Like Go, the output of a command is read in full, and text that isn't UTF-8 is
//! cleaned as Go's `strings.ToValidUTF8` does: each run of bad bytes becomes one U+FFFD.

mod command;
mod run;
mod stream;

#[cfg(test)]
pub(crate) mod test_support;

use std::fmt;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

pub(crate) use command::exit_text;
pub use command::{Command, Options};
pub use run::{DEFAULT_TIMEOUT, RunResult, Runner, extract_json};
pub use stream::{Process, StartStreamError, StreamError, StreamOptions, start_stream};

use crate::gojson::Value;

/// How long output pipes are waited for after a command exits or is stopped (Go:
/// `pipeGrace`, the `WaitDelay` of every command).
const PIPE_GRACE: Duration = Duration::from_secs(5);

/// How often a running command is checked, once it has run for a while (see [`Pauses`]).
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// The pauses between two looks at a running program: very short at first, as git is often done
/// within 2 ms, then a quarter longer each time. So a pause is at most a quarter of the time
/// waited so far plus the first one, and never more than the longest.
pub(crate) struct Pauses {
    next: Duration,
    longest: Duration,
}

impl Pauses {
    const FIRST: Duration = Duration::from_micros(250);

    pub(crate) fn up_to(longest: Duration) -> Self {
        Self {
            next: Self::FIRST.min(longest),
            longest,
        }
    }

    pub(crate) fn next(&mut self) -> Duration {
        let pause = self.next;
        self.next = (pause + pause / 4).min(self.longest);
        pause
    }
}

/// `start + limit`, or the latest time the clock can hold if that overflows, so a huge
/// limit is a far deadline instead of a panic (Go's `time.Time.Add` doesn't panic either).
pub(crate) fn later(start: Instant, limit: Duration) -> Instant {
    let mut limit = limit;
    loop {
        if let Some(at) = start.checked_add(limit) {
            return at;
        }
        // Halving always ends: `start + 0` is `start`.
        limit /= 2;
    }
}

/// Shows env names but never their values, which may hold keys.
struct RedactedEnv<'a>(&'a std::collections::BTreeMap<String, String>);

impl fmt::Debug for RedactedEnv<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entries(self.0.keys().map(|name| (name, "<redacted>")))
            .finish()
    }
}

/// Go's `proctree.ErrUnconfirmed`.
pub(crate) const UNCONFIRMED: &str = "could not confirm that all started processes have stopped";

/// A JSON object, as Go's `map[string]any`.
pub type Map = std::collections::BTreeMap<String, Value>;

/// It couldn't be confirmed that a command and everything it started have stopped
/// (Go: an error wrapping `proctree.ErrUnconfirmed`). Something may still be running and
/// writing files.
///
/// It may hold several failures, written one per line like Go's `errors.Join`. Each
/// starts with "could not confirm that all started processes have stopped".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unconfirmed {
    failures: Vec<String>,
}

impl Unconfirmed {
    /// `failures`, each already in Go's words.
    pub(crate) fn new(failures: Vec<String>) -> Self {
        Self { failures }
    }

    /// Go's plain `proctree.ErrUnconfirmed`.
    pub(crate) fn plain() -> Self {
        Self::new(vec![UNCONFIRMED.to_owned()])
    }

    /// Adds the failures of `other` after these (Go: `errors.Join`).
    pub(crate) fn join(this: Option<Self>, other: Self) -> Self {
        match this {
            Some(mut this) => {
                this.failures.extend(other.failures);
                this
            }
            None => other,
        }
    }
}

impl fmt::Display for Unconfirmed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.failures.join("\n"))
    }
}

impl std::error::Error for Unconfirmed {}

impl From<orchestra_platform::proctree::Unconfirmed> for Unconfirmed {
    fn from(err: orchestra_platform::proctree::Unconfirmed) -> Self {
        Self::new(vec![err.to_string()])
    }
}

/// Go's `proctree.WaitExit` error: the main process wasn't reaped within `limit`.
fn not_reaped(limit: Duration) -> Unconfirmed {
    Unconfirmed::new(vec![format!(
        "{UNCONFIRMED}: the main process did not exit within {}",
        orchestra_platform::go_duration(limit)
    )])
}

/// Go's `strings.ToValidUTF8(s, "�")`: each run of bytes that isn't UTF-8 becomes
/// one U+FFFD.
pub(crate) fn to_valid_utf8(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut in_bad_run = false;
    for chunk in bytes.utf8_chunks() {
        if !chunk.valid().is_empty() {
            out.push_str(chunk.valid());
            in_bad_run = false;
        }
        if !chunk.invalid().is_empty() && !in_bad_run {
            out.push('\u{fffd}');
            in_bad_run = true;
        }
    }
    out
}

/// Output collected from a pipe by a reader thread, and read while it may still grow
/// (Go: `lockedBuffer`).
#[derive(Debug, Default)]
struct Buffer(Mutex<Vec<u8>>);

impl Buffer {
    fn append(&self, data: &[u8]) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(data);
    }

    /// How many bytes there are so far.
    fn len(&self) -> usize {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// The output so far, cleaned like Go's `lockedBuffer.String`.
    fn text(&self) -> String {
        to_valid_utf8(&self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Copies `pipe` into `buffer` on a new thread until the pipe ends, then sends on `done`
/// (Go: the copying goroutines of `exec.Cmd`). Read errors end the copy, as in Go,
/// where `Wait` reports them only in cases the runner ignores.
fn copy_to_buffer(
    mut pipe: impl std::io::Read + Send + 'static,
    buffer: Arc<Buffer>,
    done: std::sync::mpsc::Sender<()>,
) {
    let spawned = std::thread::Builder::new().spawn(move || {
        let mut chunk = [0_u8; 32 * 1024];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => buffer.append(&chunk[..n]),
            }
        }
        let _sent = done.send(());
    });
    // Without a thread the output is lost, and nothing waits for it: `done`'s sender is
    // dropped with the closure, so waiting for it ends at once.
    drop(spawned);
}

/// Something that happens once and can be waited for, such as an exit (Go: a channel
/// that is closed).
#[derive(Debug)]
struct Latch<T: Clone> {
    value: Mutex<Option<T>>,
    changed: Condvar,
}

impl<T: Clone> Default for Latch<T> {
    fn default() -> Self {
        Self {
            value: Mutex::new(None),
            changed: Condvar::new(),
        }
    }
}

impl<T: Clone> Latch<T> {
    /// Sets the value if it isn't set yet, and wakes every waiter.
    fn set(&self, value: T) {
        let mut slot = self.value.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(value);
        }
        self.changed.notify_all();
    }

    fn get(&self) -> Option<T> {
        self.value
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn is_set(&self) -> bool {
        self.get().is_some()
    }

    /// The value, waiting at most `limit` for it to be set.
    fn wait_timeout(&self, limit: Duration) -> Option<T> {
        let deadline = later(Instant::now(), limit);
        let mut slot = self.value.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(value) = slot.as_ref() {
                return Some(value.clone());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            slot = self
                .changed
                .wait_timeout(slot, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// The exit code Go's `ProcessState.ExitCode` reports: on Windows the unsigned code
/// (`exit -1` is 4294967295), on Linux and macOS -1 for a process ended by a signal.
fn exit_code(status: std::process::ExitStatus) -> i64 {
    match status.code() {
        #[cfg(windows)]
        Some(code) => i64::from(u32::from_ne_bytes(code.to_ne_bytes())),
        #[cfg(not(windows))]
        Some(code) => i64::from(code),
        None => -1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_grow_with_the_time_waited_up_to_the_longest() {
        let mut pauses = Pauses::up_to(POLL_INTERVAL);
        let mut waited = Duration::ZERO;
        for _ in 0..100 {
            let pause = pauses.next();
            assert!(pause <= POLL_INTERVAL);
            assert!(
                pause <= Pauses::FIRST + waited / 4,
                "{pause:?} after {waited:?}"
            );
            waited += pause;
        }
        assert_eq!(pauses.next(), POLL_INTERVAL);
        let short = Duration::from_micros(100);
        assert_eq!(Pauses::up_to(short).next(), short);
    }
}
