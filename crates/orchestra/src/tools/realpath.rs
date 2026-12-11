//! Resolving links like Python's `realpath(strict=False)` (Go:
//! `internal/tools/realpath_{windows,unix}.go`), and the link checks of the file tools.

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub(super) use unix::{link_count, link_kind, realpath};
#[cfg(windows)]
pub(super) use windows::{link_count, link_kind, realpath};
