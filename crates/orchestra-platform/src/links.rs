//! What Go's file tools ask Windows about links (Go: `reparseTag`, `linkKind`,
//! `linkCount` and `powershellPath` in `internal/tools/realpath_windows.go` and
//! `shell_windows.go`). Windows only: on Linux and macOS the standard library has it.

mod windows;

pub use windows::{
    REPARSE_TAG_MOUNT_POINT, REPARSE_TAG_SYMLINK, link_count, reparse_tag, system_powershell,
};
