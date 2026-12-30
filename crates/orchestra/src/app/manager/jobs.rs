//! Background jobs, counted so shutdown can wait for them (Go: the `jobs`
//! `sync.WaitGroup` and `WaitJobs`).

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use super::{Manager, lock};

/// How many jobs are running.
#[derive(Default)]
pub(in crate::app) struct Jobs {
    running: Mutex<usize>,
    changed: Condvar,
}

/// A running job; dropping it, also in a panic, ends the job.
pub(in crate::app) struct Running(Arc<Jobs>);

impl Jobs {
    pub(in crate::app) fn start(self: &Arc<Self>) -> Running {
        *lock(&self.running) += 1;
        Running(Arc::clone(self))
    }

    /// Waits up to `limit` until no job runs; whether that happened.
    pub(in crate::app) fn wait(&self, limit: Duration) -> bool {
        let (running, _) = self
            .changed
            .wait_timeout_while(lock(&self.running), limit, |running| *running > 0)
            .unwrap_or_else(PoisonError::into_inner);
        *running == 0
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        *lock(&self.0.running) -= 1;
        self.0.changed.notify_all();
    }
}

impl Manager {
    /// Waits until background review jobs (Verify) have finished, `limit` at most;
    /// whether they have (Go: `WaitJobs`, and the limit in `App.Close`).
    pub(crate) fn wait_jobs(&self, limit: Duration) -> bool {
        self.jobs.wait(limit)
    }
}
