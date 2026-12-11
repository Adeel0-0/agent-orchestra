//! Helpers shared by the tools tests.

use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};

use orchestra_platform::gopath::{self, Style};

use super::{Arg, Args, decode};

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A new empty temporary folder (its resolved path), removed when the test ends.
pub(super) struct TempDir(pub(super) String);

impl TempDir {
    pub(super) fn new() -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("orchestra-tools-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        let resolved = super::realpath::realpath(path.to_str().unwrap()).unwrap();
        Self(resolved)
    }

    /// `rel` (with `/` separators) inside the folder.
    pub(super) fn join(&self, rel: &str) -> String {
        gopath::join(Style::NATIVE, &self.0, &rel.replace('/', super::paths::SEP))
    }

    /// Writes `text` to `rel`, creating its parent folders.
    pub(super) fn write(&self, rel: &str, text: &str) {
        let p = self.join(rel);
        fs::create_dir_all(gopath::dir(Style::NATIVE, &p)).unwrap();
        fs::write(&p, text).unwrap();
    }

    pub(super) fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.join(rel)).unwrap()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // Doesn't follow junctions or symlinks.
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Arguments decoded like the player does (Go's `jsonArgs`).
pub(super) fn json_args(json: &str) -> Args {
    match decode(json.as_bytes()).unwrap() {
        Arg::Object(members) => members,
        other => panic!("not an object: {other:?}"),
    }
}

/// String arguments.
pub(super) fn str_args(pairs: &[(&str, &str)]) -> Args {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), Arg::String((*v).to_owned())))
        .collect()
}

/// Makes a junction with `cmd /c mklink /J` (Go: `mklinkJ`).
#[cfg(windows)]
pub(super) fn mklink_j(link: &str, target: &str) {
    let out = std::process::Command::new("cmd.exe")
        .args(["/c", "mklink", "/J", link, target])
        .output()
        .unwrap();
    assert!(out.status.success(), "mklink /J: {out:?}");
}

/// The stack size of tokio's `spawn_blocking` threads, where the app runs the tools.
pub(super) const BLOCKING_STACK: usize = 2 * 1024 * 1024;

/// Runs `f` on a thread with [`BLOCKING_STACK`] bytes of stack and returns its result.
/// A stack overflow aborts the whole test run, so a failure is loud.
pub(super) fn on_small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(BLOCKING_STACK)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap()
}

/// Fails in CI (`CI` set), where every test must really run; elsewhere prints why the
/// test is skipped. Returns so the caller can `return` after it.
pub(super) fn skip_or_fail(reason: &str) {
    assert!(
        std::env::var_os("CI").is_none(),
        "{reason} (tests may not skip in CI)"
    );
    eprintln!("skipped: {reason}");
}
