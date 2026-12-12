//! Folder helpers of the session manager: the writer lock's folder and overlap checks.

use std::fs;

use orchestra_platform::gopath::{self, Style};

use super::{ApiError, RUNTIME_IGNORE, conflict};
use crate::core::bus::LockManager;
use crate::store::{normcase, resolve_strict};

/// Go's `openRuntimeLock`: the writer lock in `<folder>/.orchestra`, which must be a
/// plain folder if it exists; a missing `.gitignore` is written (a failure is only
/// logged).
pub(crate) fn open_runtime_lock(folder: &str, log: impl Fn(&str)) -> Result<LockManager, ApiError> {
    let dir = gopath::join(Style::NATIVE, folder, ".orchestra");
    if fs::symlink_metadata(&dir).is_ok() && !crate::store::is_plain_dir(dir.as_ref()) {
        return Err(conflict(
            "The folder's .orchestra entry is not a plain folder; remove it and try again",
        ));
    }
    let writer = LockManager::new(&dir).map_err(|err| ApiError::Internal(err.to_string()))?;
    let ignore = gopath::join(Style::NATIVE, &dir, ".gitignore");
    if fs::symlink_metadata(&ignore).is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
        && let Err(err) = crate::core::config::write_file(&ignore, RUNTIME_IGNORE.as_bytes())
    {
        log(&format!("orchestra app: could not write {ignore}: {err}"));
    }
    Ok(writer)
}

/// Go's `resolveLoose`: `Path(p).resolve()` without strict; it never fails.
pub(super) fn resolve_loose(p: &str) -> String {
    if let Ok(resolved) = resolve_strict(p) {
        return resolved;
    }
    crate::core::config::go_abs(p).unwrap_or_else(|_| gopath::clean(Style::NATIVE, p))
}

/// Go's `overlaps`: either folder contains the other (case-insensitive on Windows).
pub(crate) fn overlaps(a: &str, b: &str) -> bool {
    within(a, b) || within(b, a)
}

/// Go's `within`.
pub(crate) fn within(child: &str, parent: &str) -> bool {
    let c = normcase(&gopath::clean(Style::NATIVE, child));
    let mut p = normcase(&gopath::clean(Style::NATIVE, parent));
    if c == p {
        return true;
    }
    let sep = normcase(std::path::MAIN_SEPARATOR_STR);
    if !p.ends_with(&sep) {
        p.push_str(&sep);
    }
    c.starts_with(&p)
}
