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
    in_child_with(test, dir, &[("PATH", path)])
}

/// [`in_child`] with other environment variables than `PATH`.
pub(crate) fn in_child_with(test: &str, dir: &Path, vars: &[(&str, OsString)]) -> Option<PathBuf> {
    if std::env::var_os(CHILD_TEST).is_some_and(|name| name == test) {
        return std::env::var_os(CHILD_DIR).map(PathBuf::from);
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_TEST, test)
        .env(CHILD_DIR, dir)
        .envs(vars.iter().map(|(name, value)| (name, value)))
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

/// Runs test `test` in a child whose `git` can do something just before a command runs, which
/// is after the last look at the settings. In the child, returns what sets that up. `dir` is
/// an empty folder. Only on Unix: the made-up git is a shell script.
#[cfg(unix)]
pub(crate) fn racing_git(test: &str, dir: &Path) -> Option<RacingGit> {
    use std::os::unix::fs::PermissionsExt as _;
    let real = orchestra_platform::find::resolve("git").unwrap();
    let (real, bin) = (real.display(), dir.display());
    let script = format!(
        "#!/bin/sh\nfor a in \"$@\"; do\n  if [ -e '{bin}/race' ] && [ \"$a\" = \"$(cat '{bin}/verb')\" ]; \
         then\n    mv '{bin}/race' '{bin}/raced'\n    PATH='{bin}/none':\"${{PATH#*:}}\" sh '{bin}/raced'\n  \
         fi\ndone\nexec '{real}' \"$@\"\n"
    );
    if std::env::var_os(CHILD_TEST).is_none() {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("git"), script).unwrap();
        std::fs::set_permissions(dir.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    in_child(test, dir, path_with(dir)).map(RacingGit)
}

/// The made-up git's folder.
#[cfg(unix)]
pub(crate) struct RacingGit(PathBuf);

#[cfg(unix)]
impl RacingGit {
    /// Runs the shell script `change` once, just before the next git command named `verb`.
    pub(crate) fn before(&self, verb: &str, change: &str) {
        std::fs::write(self.0.join("verb"), verb).unwrap();
        std::fs::write(self.0.join("race"), change).unwrap();
    }

    /// As [`RacingGit::before`], but waits for a command named `first` and then runs just
    /// before the next one named `verb`.
    pub(crate) fn after_then_before(&self, first: &str, verb: &str, change: &str) {
        let dir = self.0.display();
        std::fs::write(self.0.join("next"), change).unwrap();
        self.before(
            first,
            &format!("echo {verb} > '{dir}/verb' && mv '{dir}/next' '{dir}/race'"),
        );
    }

    /// Fails if the change never came.
    pub(crate) fn assert_raced(&self) {
        let waiting = ["race", "next"].map(|name| self.0.join(name).exists());
        assert_eq!(waiting, [false; 2], "the git command never ran");
    }
}

/// `dir` in front of this process's `PATH`.
pub(crate) fn path_with(dir: &Path) -> OsString {
    let mut dirs = vec![dir.to_path_buf()];
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    std::env::join_paths(dirs).unwrap()
}
