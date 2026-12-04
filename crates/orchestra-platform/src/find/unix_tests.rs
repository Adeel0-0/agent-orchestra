//! Program finder tests for Linux and macOS (they only run in CI).

use super::tests::TempDir;
use super::{Env, resolve_with};
use std::path::{Path, PathBuf};

fn env(path: &str) -> Env {
    Env::with_path(path)
}

#[test]
fn finds_an_executable_on_path() {
    let temp = TempDir::new("unix-path");
    temp.file("bin/agent", "#!/bin/sh");
    let found = resolve_with("agent", &env(&temp.path("bin")), Path::new(""));
    assert_eq!(found, Some(PathBuf::from(temp.path("bin/agent"))));
}

/// Go: `findExecutable` asks the system whether we may run the file.
#[test]
fn a_file_we_may_not_run_is_skipped() {
    use std::os::unix::fs::PermissionsExt;
    let temp = TempDir::new("unix-noexec");
    let file = temp.file("bin/agent", "");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        resolve_with("agent", &env(&temp.path("bin")), Path::new("")),
        None
    );
}

/// Go: `ErrDot`. An empty entry means the current folder, and relative entries are
/// refused.
#[test]
fn a_program_through_the_current_folder_is_never_found() {
    let temp = TempDir::new("unix-dot");
    temp.file("agent", "");
    temp.file("bin/agent", "");
    assert_eq!(resolve_with("agent", &env(":"), &temp.0), None);
    assert_eq!(resolve_with("agent", &env(":/nonexistent"), &temp.0), None);
    assert_eq!(resolve_with("agent", &env("bin"), &temp.0), None);
}

#[test]
fn a_path_with_a_slash_is_checked_as_given() {
    let temp = TempDir::new("unix-given");
    temp.file("bin/agent", "");
    assert_eq!(
        resolve_with("bin/agent", &env(""), &temp.0),
        Some(PathBuf::from("bin/agent"))
    );
    assert_eq!(resolve_with("bin/missing", &env(""), &temp.0), None);
}
