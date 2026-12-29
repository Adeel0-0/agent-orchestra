//! What the runner tests share: temporary folders and the helper program.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Go's `helperEnv`: the variable that tells the helper what to play.
pub(super) const HELPER_ENV: &str = "ORCHESTRA_RUNNER_HELPER";

static NEXT: AtomicUsize = AtomicUsize::new(0);

static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Runs the tests that start processes one at a time, as Go's tests in one package run.
/// Their time limits (a 1 s timeout that must see the child's first line, markers
/// written 3 s later) assume a computer that isn't busy starting dozens of other
/// processes at once.
pub(crate) fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A new empty temporary folder, removed when the test ends (Go: `t.TempDir`).
pub(crate) struct TempDir(pub(crate) PathBuf);

impl TempDir {
    pub(crate) fn new() -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("orchestra-runner-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub(crate) fn text(&self) -> String {
        self.0.to_str().unwrap().to_owned()
    }

    pub(crate) fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The helper program, `examples/runner_helper.rs` (Go: `os.Args[0]`, the test binary,
/// which plays the helper when `helperEnv` is set).
pub(super) fn helper() -> String {
    example("runner_helper")
}

/// The path of an example. `cargo test` builds examples into the profile's `examples/`
/// folder, which is in one of the folders above this test binary (how deep depends on
/// Cargo's layout).
pub(crate) fn example(name: &str) -> String {
    let exe = std::env::current_exe().unwrap();
    let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let path = exe
        .ancestors()
        .skip(1)
        .map(|dir| dir.join("examples").join(&name))
        .find(|path| path.is_file());
    let Some(path) = path else {
        panic!("examples/{name} is missing: run `cargo test` without `--lib` so it is built");
    };
    path.to_str().unwrap().to_owned()
}

/// Go: `quoted`.
pub(super) fn quoted(path: &str) -> String {
    format!("\"{path}\"")
}

/// The helper's environment for `mode`, with `MARKER` if given.
pub(super) fn env(mode: &str, marker: Option<&Path>) -> std::collections::BTreeMap<String, String> {
    let mut env = std::collections::BTreeMap::new();
    env.insert(HELPER_ENV.to_owned(), mode.to_owned());
    if let Some(marker) = marker {
        env.insert("MARKER".to_owned(), marker.to_str().unwrap().to_owned());
    }
    env
}

/// Waits `wait`, then fails if `marker` exists: a process the test should have ended
/// wrote it.
pub(crate) fn assert_never_written(marker: &Path, wait: Duration, what: &str) {
    std::thread::sleep(wait);
    assert!(!marker.exists(), "{what}");
}

/// Fails if `start` was more than `limit` ago.
pub(super) fn assert_within(start: Instant, limit: Duration, what: &str) {
    let took = start.elapsed();
    assert!(took <= limit, "{what} took {took:?}");
}
