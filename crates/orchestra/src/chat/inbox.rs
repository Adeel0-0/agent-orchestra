//! What a conversation waits for: typed lines, signals and the end of a turn (Go: the
//! channels of `internal/chat/chat.go`, which its `select`s wait on together).

use std::io::{BufRead as _, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::players::{Context, SendError};

/// How long a write may take once a signal came: it may be blocked.
pub(super) const BLOCKED_LIMIT: Duration = Duration::from_secs(1);

/// What a turn's send returned.
pub(super) type Sent = Result<(), SendError>;

/// Shared between the conversation, a turn's thread, the thread that reads stdin and the
/// Ctrl+C handler. Clones are the same inbox.
#[derive(Clone)]
pub(crate) struct Inbox(Arc<Shared>);

struct Shared {
    /// Stdin, until the first line is wanted. A one-shot turn never reads stdin unless it
    /// must.
    input: Mutex<Option<Box<dyn Read + Send>>>,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    /// Ctrl+C was pressed and not answered yet. Pressing it again changes nothing.
    interrupted: bool,
    /// The signal that ends the program, once there was one.
    ended_by: Option<i32>,
    /// The next line; the reader waits until it was taken.
    line: Option<String>,
    /// No line will come after `line`.
    ended: bool,
    /// The running turn's result, once there is one.
    sent: Option<Sent>,
}

/// What came at the prompt.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Typed {
    Line(String),
    End,
    Interrupted,
}

impl Inbox {
    pub(super) fn new(input: Box<dyn Read + Send>) -> Self {
        Self(Arc::new(Shared {
            input: Mutex::new(Some(input)),
            state: Mutex::default(),
            changed: Condvar::new(),
        }))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.lock());
        self.0.changed.notify_all();
    }

    /// Waits until `ready` finds something.
    fn wait<T>(&self, mut ready: impl FnMut(&mut State) -> Option<T>) -> T {
        let mut state = self.lock();
        loop {
            if let Some(found) = ready(&mut state) {
                return found;
            }
            state = self
                .0
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Ctrl+C (`None`), or a signal that ends the program: a closed terminal, `kill`, Ctrl+\,
    /// or an output that nobody reads any more.
    pub(crate) fn signal(&self, ending: Option<i32>) {
        self.change(|state| match ending {
            None => state.interrupted = true,
            Some(_) => state.ended_by = state.ended_by.or(ending),
        });
    }

    /// The signal that ends the program, if there was one.
    pub(super) fn ended_by(&self) -> Option<i32> {
        self.lock().ended_by
    }

    /// Runs `write` on a thread of its own, because it can wait for ever (a paused pager).
    /// Returns whether it was done before any signal, or shortly after one (Go: `say`). With
    /// `ending`, a signal was there already.
    pub(super) fn written(&self, ending: bool, write: impl FnOnce() + Send + 'static) -> bool {
        let done = Arc::new(AtomicBool::new(false));
        let (inbox, wrote) = (self.clone(), Arc::clone(&done));
        let started = std::thread::Builder::new().spawn(move || {
            write();
            wrote.store(true, Ordering::SeqCst);
            inbox.change(|_| {});
        });
        if started.is_err() {
            return true; // the text is lost, but nothing is blocked
        }
        let mut until = None;
        let mut state = self.lock();
        loop {
            if done.load(Ordering::SeqCst) {
                return true;
            }
            if until.is_none() && (ending || state.interrupted || state.ended_by.is_some()) {
                until = Some(crate::runner::later(Instant::now(), BLOCKED_LIMIT));
            }
            let left = until.map_or(Duration::MAX, |until| {
                until.saturating_duration_since(Instant::now())
            });
            if left.is_zero() {
                return false;
            }
            state = self
                .0
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// The running turn's send returned.
    pub(super) fn sent(&self, result: Sent) {
        self.change(|state| state.sent = Some(result));
    }

    /// Starts to read lines, if that didn't happen yet: on a thread of its own, so that a
    /// prompt can also wait for Ctrl+C. A reader that waits for a line stays until stdin
    /// closes.
    fn start_reading(&self) {
        let input = self
            .0
            .input
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(input) = input else {
            return;
        };
        let inbox = self.clone();
        let started = std::thread::Builder::new().spawn(move || {
            let mut input = BufReader::new(input);
            loop {
                let mut line = Vec::new();
                let read = input.read_until(b'\n', &mut line);
                // Without its end it is the last one, also on a terminal, which could give more.
                let whole = line.last() == Some(&b'\n');
                if !line.is_empty() {
                    if whole {
                        line.pop();
                    }
                    if line.last() == Some(&b'\r') {
                        line.pop();
                    }
                    let line = orchestra_platform::keys::text_from_bytes(&line);
                    inbox.wait(|state| state.line.is_none().then_some(()));
                    inbox.change(|state| state.line = Some(line));
                }
                if read.is_err() || !whole {
                    break;
                }
            }
            inbox.change(|state| state.ended = true);
        });
        if started.is_err() {
            self.change(|state| state.ended = true);
        }
    }

    /// The next thing at the prompt. Signals come first.
    pub(super) fn typed(&self) -> Typed {
        self.start_reading();
        self.wait(|state| {
            if std::mem::take(&mut state.interrupted) || state.ended_by.is_some() {
                return Some(Typed::Interrupted);
            }
            let line = self.take_line(state)?;
            Some(line.map_or(Typed::End, Typed::Line))
        })
    }

    /// The answer to a question during a turn: `None` when the input ended, after a signal, or
    /// when `ctx` was cancelled, also if an answer came at the same time.
    pub(super) fn answer(&self, ctx: &Context) -> Option<String> {
        self.start_reading();
        self.wait(|state| {
            if state.interrupted || state.ended_by.is_some() {
                // Before the agent gets its "no": it must not go on and show more.
                ctx.cancel();
            }
            if ctx.is_cancelled() {
                return Some(None);
            }
            self.take_line(state)
        })
    }

    /// Reads until a line is waiting to be taken.
    #[cfg(test)]
    pub(super) fn wait_for_a_line(&self) {
        self.start_reading();
        self.wait(|state| state.line.is_some().then_some(()));
    }

    /// Waits for the turn's result, or `None` for a signal, which comes first and cancels
    /// `ctx`: here, so that there is no moment in which a question could still be answered.
    pub(super) fn turn_ended(&self, ctx: &Context) -> Option<Sent> {
        self.wait(|state| {
            if std::mem::take(&mut state.interrupted) || state.ended_by.is_some() {
                ctx.cancel();
                self.0.changed.notify_all(); // a question on the screen
                return Some(None);
            }
            state.sent.take().map(Some)
        })
    }

    /// Waits at most `limit` for the turn's result.
    pub(super) fn turn_ended_within(&self, limit: Duration) -> Option<Sent> {
        let until = crate::runner::later(Instant::now(), limit);
        let mut state = self.lock();
        loop {
            if let Some(sent) = state.sent.take() {
                return Some(sent);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            state = self
                .0
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// The next line, `Some(None)` at the end of the input. The reader may bring another one.
    fn take_line(&self, state: &mut State) -> Option<Option<String>> {
        match state.line.take() {
            Some(line) => {
                self.0.changed.notify_all();
                Some(Some(line))
            }
            None => state.ended.then_some(None),
        }
    }
}
