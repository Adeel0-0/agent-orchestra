//! Runs one test again in a child process with another `PATH`.
//!
//! Go tests change `PATH` with `t.Setenv`. Here `std::env::set_var` is unsafe (edition
//! 2024) and this crate forbids unsafe code; it would also race with tests running at
//! the same time. So a test that needs its own `PATH` starts the test binary again,
//! running only itself, with that `PATH`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Tells the child which test it is running.
const CHILD_TEST: &str = "ORCHESTRA_TEST_CHILD";
/// The folder the parent made for the child.
const CHILD_DIR: &str = "ORCHESTRA_TEST_CHILD_DIR";

/// In the child, returns the folder `dir` that the parent passed. In the parent, runs
/// test `test` (a full path such as `runner::run::shimguard_tests::name`) in a child
/// with `PATH` set to `path`, fails if it fails, and returns `None`.
pub(crate) fn in_child(test: &str, dir: &Path, path: OsString) -> Option<PathBuf> {
    if std::env::var_os(CHILD_TEST).is_some_and(|name| name == test) {
        return std::env::var_os(CHILD_DIR).map(PathBuf::from);
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_TEST, test)
        .env(CHILD_DIR, dir)
        .env("PATH", path)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("1 passed"),
        "child test {test} failed:\n{stdout}\n{stderr}"
    );
    None
}

/// `dir` in front of this process's `PATH`.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only the Windows shim tests use it")
)]
pub(crate) fn path_with(dir: &Path) -> OsString {
    let mut dirs = vec![dir.to_path_buf()];
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    std::env::join_paths(dirs).unwrap()
}
