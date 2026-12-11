//! A cancellation signal shared between threads and tasks (Go: `context.Context` with
//! `context.WithCancel`, the only part of it the players use).

use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use tokio::sync::Notify;

/// A cancellation signal. Clones share it. A [`Context::child`] is cancelled with its
/// parent, never the other way round. Waiting works from threads ([`Context::wait`])
/// and from async code ([`Context::cancelled`]).
#[derive(Clone, Debug, Default)]
pub struct Context {
    inner: Arc<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    state: Mutex<State>,
    changed: Condvar,
    notify: Notify,
}

#[derive(Debug, Default)]
struct State {
    cancelled: bool,
    children: Vec<Weak<Inner>>,
}

impl Context {
    /// A context that is not cancelled (Go: `context.WithCancel(context.Background())`).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A context that is cancelled when this one is, or when it is cancelled itself
    /// (Go: `context.WithCancel(ctx)`).
    #[must_use]
    pub fn child(&self) -> Self {
        let child = Self::new();
        let mut state = self.lock();
        if state.cancelled {
            drop(state);
            child.cancel();
        } else {
            state.children.retain(|c| c.strong_count() > 0);
            state.children.push(Arc::downgrade(&child.inner));
        }
        child
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Cancels this context and its children. Safe to call more than once.
    pub fn cancel(&self) {
        cancel_inner(&self.inner);
    }

    /// Whether it was cancelled (Go: `ctx.Err() != nil`).
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.lock().cancelled
    }

    /// Blocks the thread until it is cancelled.
    pub fn wait(&self) {
        let mut state = self.lock();
        while !state.cancelled {
            state = self
                .inner
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Blocks the thread until it is cancelled or `limit` has passed; true if it was
    /// cancelled.
    #[must_use]
    pub fn wait_timeout(&self, limit: Duration) -> bool {
        let until = crate::runner::later(Instant::now(), limit);
        let mut state = self.lock();
        while !state.cancelled {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            state = self
                .inner
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }

    /// Waits in async code until it is cancelled (Go: `<-ctx.Done()`).
    pub async fn cancelled(&self) {
        loop {
            let mut notified = std::pin::pin!(self.inner.notify.notified());
            notified.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

fn cancel_inner(inner: &Arc<Inner>) {
    let children = {
        let mut state = inner.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.cancelled {
            return;
        }
        state.cancelled = true;
        std::mem::take(&mut state.children)
    };
    inner.changed.notify_all();
    inner.notify.notify_waiters();
    for child in children {
        if let Some(child) = child.upgrade() {
            cancel_inner(&child);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn children_follow_their_parent_only() {
        let parent = Context::new();
        let child = parent.child();
        let other = child.child();
        other.cancel();
        assert!(!child.is_cancelled() && !parent.is_cancelled());
        parent.cancel();
        assert!(child.is_cancelled());
        assert!(
            parent.child().is_cancelled(),
            "a late child starts cancelled"
        );
        assert!(child.wait_timeout(Duration::ZERO));
        assert!(!Context::new().wait_timeout(Duration::from_millis(1)));
    }

    #[test]
    fn a_thread_and_a_task_are_woken() {
        let ctx = Context::new();
        let waiter = {
            let ctx = ctx.clone();
            std::thread::spawn(move || ctx.wait())
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap_or_else(|err| panic!("runtime: {err}"));
        let woken = {
            let ctx = ctx.clone();
            std::thread::spawn(move || rt.block_on(ctx.cancelled()))
        };
        ctx.cancel();
        assert!(waiter.join().is_ok() && woken.join().is_ok());
    }
}
