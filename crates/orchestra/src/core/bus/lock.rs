//! The lease-based single-writer lock (Go: `internal/bus/lock.go`).

use std::fmt;
use std::fs;
use std::path::Path;

use orchestra_platform::gopath::{self, Style};
use orchestra_platform::lock::{GUARD_FILE, GuardLock, GuardLockError};

use super::{go_remove, retry_sharing};
use crate::core::config::{PathError, go_abs, is_not_exist, mkdir_all, write_file};
use crate::core::model::{self, Map};
use crate::core::pyjson::{self, MarshalError};
use crate::gojson::{self, Value};

/// The writer lock in `<dir>/writer.lock` (Go: `LockManager`). Every read-decide-write
/// happens while holding the operating system lock on `writer.lock.guard`, so two agents
/// (in Rust, Go or Python) can never both see "unlocked" and both claim it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockManager {
    /// The folder, absolute.
    pub dir: String,
    /// `<dir>/writer.lock`, the lock itself as JSON.
    pub lock_file: String,
    /// `<dir>/writer.lock.guard`, the file the operating system lock is taken on.
    pub guard_file: String,
}

/// Why a [`LockManager`] operation failed.
#[derive(Debug)]
pub enum LockError {
    /// The guard lock couldn't be taken: `open <guard>: …`, `locking <guard>: …`, or on
    /// Windows `timed out waiting for <guard>` after 10 seconds.
    Guard(GuardLockError),
    /// The operation ran but the guard lock couldn't be released: `unlocking <guard>: …`.
    /// Go returns the operation's result together with this error; it is kept in `ok`.
    Unlock {
        /// What the operation returned.
        ok: bool,
        /// The unlock error.
        source: GuardLockError,
    },
    /// The lock couldn't be written as JSON (a NaN or an infinity in it).
    Encode(MarshalError),
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Guard(err) | Self::Unlock { source: err, .. } => err.fmt(f),
            Self::Encode(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for LockError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Guard(err) | Self::Unlock { source: err, .. } => Some(err),
            Self::Encode(err) => Some(err),
        }
    }
}

/// Why [`LockManager::with_guard`] failed: the guard lock, or the function's own error.
#[derive(Debug)]
pub enum GuardedError<E> {
    /// Taking or releasing the guard lock failed.
    Lock(LockError),
    /// The function failed. Like Go, this wins over a failure to release the lock.
    Func(E),
}

impl<E: fmt::Display> fmt::Display for GuardedError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lock(err) => err.fmt(f),
            Self::Func(err) => err.fmt(f),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for GuardedError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Lock(err) => Some(err),
            Self::Func(err) => Some(err),
        }
    }
}

/// What a guarded function returns: Go's `(bool, error)`.
type Guarded<T> = Result<bool, T>;

impl LockManager {
    /// Makes `dir` absolute and creates it if needed (Go: `NewLockManager`).
    ///
    /// # Errors
    ///
    /// [`PathError`] with Go's text if the folder can't be made absolute or created.
    pub fn new(dir: &str) -> Result<Self, PathError> {
        let abs = go_abs(dir)?;
        mkdir_all(&abs)?;
        Ok(Self {
            lock_file: gopath::join(Style::NATIVE, &abs, "writer.lock"),
            guard_file: gopath::join(Style::NATIVE, &abs, GUARD_FILE),
            dir: abs,
        })
    }

    /// Go's `withGuard`: runs `f` while holding the guard lock and always releases it.
    /// The guard file is opened, not created with its folder: the folder was made by
    /// [`LockManager::new`].
    fn guarded<E>(
        &self,
        f: impl FnOnce() -> Guarded<E>,
        lock_error: impl Fn(LockError) -> E,
    ) -> Guarded<E> {
        let guard = GuardLock::acquire_existing(Path::new(&self.dir))
            .map_err(|err| lock_error(LockError::Guard(err)))?;
        let result = f();
        match (guard.release(), result) {
            (Err(source), Ok(ok)) => Err(lock_error(LockError::Unlock { ok, source })),
            (_, result) => result,
        }
    }

    /// Runs `f` while holding the guard lock (Go: `WithGuard`). Tests use it to show that
    /// a holder in one language blocks a claimant in another.
    ///
    /// # Errors
    ///
    /// [`GuardedError::Func`] with `f`'s error, else [`GuardedError::Lock`] if the guard
    /// lock couldn't be taken or released.
    pub fn with_guard<E>(&self, f: impl FnOnce() -> Result<(), E>) -> Result<(), GuardedError<E>> {
        self.guarded(
            || f().map(|()| true).map_err(GuardedError::Func),
            GuardedError::Lock,
        )
        .map(|_| ())
    }

    /// Claims the writer lock (Go: `Acquire`). Refuses (`Ok(false)`) when an unexpired
    /// lock is held by a different agent, unless `force`. The same agent claiming again
    /// refreshes the lease. A failed write of the lock file is also `Ok(false)`, as in Go.
    ///
    /// # Errors
    ///
    /// [`LockError`] if the guard lock fails or the lock can't be encoded.
    pub fn acquire(
        &self,
        task_id: &str,
        agent_id: &str,
        scope: &str,
        lease_seconds: i64,
        force: bool,
    ) -> Result<bool, LockError> {
        self.guarded(
            || {
                let now = model::now();
                if let Some(current) = self.current_lock()
                    && !force
                    && now < model::lock_expires_at(&current)
                    && !held_by(&current, agent_id)
                {
                    return Ok(false);
                }
                self.write(&pyjson::Value::Object(vec![
                    ("task_id".into(), pyjson::Value::String(task_id.to_owned())),
                    (
                        "agent_id".into(),
                        pyjson::Value::String(agent_id.to_owned()),
                    ),
                    ("scope".into(), pyjson::Value::String(scope.to_owned())),
                    ("claimed_at".into(), pyjson::Value::Float(now)),
                    (
                        "expires_at".into(),
                        pyjson::Value::Float(now + lease_seconds as f64),
                    ),
                    (
                        "pid".into(),
                        pyjson::Value::Int(i64::from(std::process::id())),
                    ),
                ]))
            },
            |err| err,
        )
    }

    /// Removes the lock (Go: `Release`). With a non-empty `agent_id` that is not the
    /// holder it refuses (`Ok(false)`) unless `force`. Releasing when nothing is held
    /// succeeds. A lock file that can't be removed is `Ok(false)`, as in Go.
    ///
    /// # Errors
    ///
    /// [`LockError`] if the guard lock fails.
    pub fn release(&self, agent_id: &str, force: bool) -> Result<bool, LockError> {
        self.guarded(
            || {
                if let Err(err) = fs::metadata(&self.lock_file)
                    && is_not_exist(&err)
                {
                    return Ok(true);
                }
                if let Some(current) = self.current_lock()
                    && !force
                    && !agent_id.is_empty()
                    && !held_by(&current, agent_id)
                {
                    return Ok(false);
                }
                let removed = retry_sharing(|| match go_remove(&self.lock_file) {
                    Err(err) if is_not_exist(&err) => Ok(()),
                    other => other,
                });
                Ok(removed.is_ok())
            },
            |err| err,
        )
    }

    /// Extends the lease to now plus `extend_seconds` if `agent_id` holds the lock (Go:
    /// `Heartbeat`). The rest of the lock is written back as it was read, with its keys
    /// sorted, as Go writes a map.
    ///
    /// # Errors
    ///
    /// [`LockError`] if the guard lock fails or the lock can't be encoded.
    pub fn heartbeat(&self, agent_id: &str, extend_seconds: i64) -> Result<bool, LockError> {
        self.guarded(
            || {
                let Some(mut current) = self.current_lock() else {
                    return Ok(false);
                };
                if !held_by(&current, agent_id) {
                    return Ok(false);
                }
                current.insert(
                    "expires_at".into(),
                    Value::Number(model::now() + extend_seconds as f64),
                );
                self.write(&pyjson::Value::from(&Value::Object(current)))
            },
            |err| err,
        )
    }

    /// Reads `writer.lock` without the guard lock (Go: `CurrentLock`). Missing,
    /// unreadable, corrupt, `null` or non-object content all mean no lock.
    pub fn current_lock(&self) -> Option<Map> {
        let data = fs::read(&self.lock_file).ok()?;
        gojson::decode(&data).ok()?.into_object()
    }

    /// Whether an unexpired lock is held (Go: `IsLocked`).
    pub fn is_locked(&self) -> bool {
        self.current_lock()
            .is_some_and(|lock| model::now() < model::lock_expires_at(&lock))
    }

    /// Go's `write`: replaces `writer.lock` through a temporary file, so readers never see
    /// a partial lock. A failed write or rename is `Ok(false)`, and the temporary file is
    /// removed.
    fn write(&self, value: &pyjson::Value) -> Result<bool, LockError> {
        let data = pyjson::marshal_indent(value).map_err(LockError::Encode)?;
        let tmp = gopath::join(
            Style::NATIVE,
            &self.dir,
            &format!(".lock_{}.tmp", model::random_hex(3)),
        );
        let written = write_file(&tmp, data.as_bytes()).is_ok()
            && retry_sharing(|| fs::rename(&tmp, &self.lock_file)).is_ok();
        if !written {
            let _ = go_remove(&tmp);
        }
        Ok(written)
    }
}

/// Go's `current["agent_id"] == any(agentID)`: only the same text matches; a number, a
/// missing key or any other value never does.
fn held_by(lock: &Map, agent_id: &str) -> bool {
    matches!(lock.get("agent_id"), Some(Value::String(holder)) if holder == agent_id)
}

#[cfg(test)]
#[path = "lock_tests.rs"]
mod tests;
