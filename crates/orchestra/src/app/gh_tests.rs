//! Go's `runGH`, and `internal/app/shimguard_windows_test.go` for `gitRun`, `gitRead`
//! and `runGH` together. Each test that needs its own `PATH` runs again in a child
//! process with it.

use std::ffi::OsString;
use std::fs;
use std::path::Path;

use super::*;
use crate::app::test_dir::TestDir;
use crate::test_child::in_child;

/// A folder on `PATH` next to what a shell needs, and nothing else.
fn only(dir: &Path) -> OsString {
    if cfg!(windows) {
        return dir.as_os_str().to_owned();
    }
    std::env::join_paths([dir, Path::new("/usr/bin"), Path::new("/bin")]).unwrap()
}

/// Writes a `gh` that runs `windows` or `unix`.
fn fake_gh(dir: &Path, windows: &str, unix: &str) {
    if cfg!(windows) {
        fs::write(dir.join("gh.cmd"), windows.replace('\n', "\r\n")).unwrap();
        return;
    }
    let path = dir.join("gh");
    fs::write(&path, format!("#!/bin/sh\n{unix}")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn text(dir: &Path) -> String {
    dir.to_string_lossy().into_owned()
}

/// Go: `runGH` without `gh` on `PATH`.
#[cfg(windows)]
#[test]
fn a_missing_gh_is_a_bad_request() {
    let temp = TestDir::new("gh-missing");
    fs::create_dir_all(temp.path()).unwrap();
    let Some(dir) = in_child(
        "app::gh::tests::a_missing_gh_is_a_bad_request",
        temp.path(),
        only(temp.path()),
    ) else {
        return;
    };
    let want = "The GitHub CLI (gh) is not installed".to_owned();
    assert_eq!(run_gh(&text(&dir), &["pr"]), Err(ApiError::Request(want)));
}

/// Go's `runGH`: it runs in the given folder, never prompts, and returns stdout only.
#[test]
fn gh_runs_in_the_folder_without_prompts() {
    let temp = TestDir::new("gh-runs");
    fs::create_dir_all(temp.path().join("work")).unwrap();
    let Some(dir) = in_child(
        "app::gh::tests::gh_runs_in_the_folder_without_prompts",
        temp.path(),
        only(temp.path()),
    ) else {
        return;
    };
    fake_gh(
        &dir,
        "@echo made> here.txt\n@echo warning 1>&2\n@echo %GH_PROMPT_DISABLED%%GIT_TERMINAL_PROMPT% %*\n",
        "echo made > here.txt\necho warning >&2\necho \"$GH_PROMPT_DISABLED$GIT_TERMINAL_PROMPT $*\"\n",
    );
    let out = run_gh(&text(&dir.join("work")), &["pr", "create"]).unwrap();
    assert_eq!(out.trim(), "10 pr create");
    assert!(dir.join("work").join("here.txt").exists());
}

/// Go's `runGH`: the last line of stderr, without URL credentials.
#[test]
fn a_failing_gh_shows_its_last_line_without_credentials() {
    let temp = TestDir::new("gh-fails");
    fs::create_dir_all(temp.path()).unwrap();
    let Some(dir) = in_child(
        "app::gh::tests::a_failing_gh_shows_its_last_line_without_credentials",
        temp.path(),
        only(temp.path()),
    ) else {
        return;
    };
    fake_gh(
        &dir,
        "@echo first 1>&2\n@echo no access to https://user:fake-secret@example.com/x 1>&2\n@exit /b 1\n",
        "echo first >&2\necho no access to https://user:fake-secret@example.com/x >&2\nexit 1\n",
    );
    let Err(ApiError::Conflict(err)) = run_gh(&text(&dir), &["pr"]) else {
        panic!("want a conflict");
    };
    assert_eq!(
        err.trim_end(),
        "gh failed: no access to https://example.com/x"
    );
}

/// Go's `runGH` after `ghTimeout`.
#[test]
fn a_gh_that_runs_out_of_time_is_a_conflict() {
    let temp = TestDir::new("gh-slow");
    fs::create_dir_all(temp.path()).unwrap();
    let Some(dir) = in_child(
        "app::gh::tests::a_gh_that_runs_out_of_time_is_a_conflict",
        temp.path(),
        only(temp.path()),
    ) else {
        return;
    };
    fake_gh(&dir, "@echo ran> ran.txt\n", "echo ran > ran.txt\n");
    let want = Err(ApiError::Conflict("gh timed out".to_owned()));
    assert_eq!(run_gh_for(Duration::ZERO, &text(&dir), &["pr"]), want);
    assert!(
        !dir.join("ran.txt").exists(),
        "gh started with no time left"
    );
    if cfg!(unix) {
        fake_gh(&dir, "", "exec sleep 30\n");
        let begun = Instant::now();
        let limit = Duration::from_millis(200);
        assert_eq!(run_gh_for(limit, &text(&dir), &["pr"]), want);
        assert!(begun.elapsed() < Duration::from_secs(20));
    }
}

#[cfg(windows)]
mod shims {
    use super::*;
    use crate::app::gitread::git_read;
    use crate::app::gitrun::{GIT_WRITE_TIMEOUT, git_run};

    /// Go's `fakeShims`: `git.cmd` and `gh.cmd`, alone on `PATH`. Each records that it
    /// ran and echoes its arguments; `mk.cmd` makes a marker, so an injected `&mk` in an
    /// argument would show up as `injected.txt`.
    fn fake_shims(dir: &Path) {
        let shim = "@type nul > \"%~dp0ran.txt\"\r\n@echo %*\r\n@exit /b 0\r\n";
        fs::write(dir.join("git.cmd"), shim).unwrap();
        fs::write(dir.join("gh.cmd"), shim).unwrap();
        fs::write(dir.join("mk.cmd"), "@type nul > \"%~dp0injected.txt\"\r\n").unwrap();
    }

    #[track_caller]
    fn assert_nothing_ran<T: std::fmt::Debug, E: std::fmt::Display>(
        dir: &Path,
        what: &str,
        result: Result<T, E>,
    ) {
        let err = match result {
            Ok(out) => panic!("{what}: unsafe argument not refused: {out:?}"),
            Err(err) => err.to_string(),
        };
        assert!(err.contains("cmd.exe"), "{what}: {err}");
        for marker in ["ran.txt", "injected.txt"] {
            assert!(!dir.join(marker).exists(), "{what}: a process started");
        }
    }

    /// Runs `check` in a child whose `PATH` is only the shims' folder.
    fn with_shims(test: &str, check: impl FnOnce(&Path)) {
        let temp = TestDir::new(test);
        fs::create_dir_all(temp.path()).unwrap();
        let name = format!("app::gh::tests::shims::{test}");
        if let Some(dir) = in_child(&name, temp.path(), only(temp.path())) {
            fake_shims(&dir);
            check(&dir);
        }
    }

    /// Go: `TestGitRunRefusesUnsafeCommitMessageToGitShim`.
    #[test]
    fn git_run_refuses_unsafe_commit_message_to_git_shim() {
        with_shims("git_run_refuses_unsafe_commit_message_to_git_shim", |dir| {
            for msg in ["fix&mk", "100%PATH%", "line one\nline two", "say \"hi\""] {
                let args = ["commit", "-q", "-m", msg];
                let result = git_run(&text(dir), GIT_WRITE_TIMEOUT, &args);
                assert_nothing_ran(dir, msg, result);
            }
        });
    }

    /// Go: `TestGitReadRefusesUnsafeArgumentToGitShim`.
    #[test]
    fn git_read_refuses_unsafe_argument_to_git_shim() {
        with_shims("git_read_refuses_unsafe_argument_to_git_shim", |dir| {
            let result = git_read(&text(dir), 1024, &["diff", "x&mk"]).map(drop);
            assert_nothing_ran(dir, "git_read", result);
        });
    }

    /// Go: `TestRunGHRefusesUnsafePRTitleToGhShim`.
    #[test]
    fn run_gh_refuses_unsafe_pr_title_to_gh_shim() {
        with_shims("run_gh_refuses_unsafe_pr_title_to_gh_shim", |dir| {
            let args = ["pr", "create", "--title", "Fix&mk", "--body", "plain"];
            let result = run_gh(&text(dir), &args);
            assert!(matches!(result, Err(ApiError::Conflict(_))), "{result:?}");
            assert_nothing_ran(dir, "gh pr create", result);
        });
    }

    /// Go: `TestGitShimInAFolderWithCmdMetacharactersIsRefused`.
    #[test]
    fn git_shim_in_a_folder_with_cmd_metacharacters_is_refused() {
        let test = "git_shim_in_a_folder_with_cmd_metacharacters_is_refused";
        let temp = TestDir::new(test);
        let sub = temp.path().join("x&mk&y");
        fs::create_dir_all(&sub).unwrap();
        let path = std::env::join_paths([sub.as_path(), temp.path()]).unwrap();
        let name = format!("app::gh::tests::shims::{test}");
        let Some(dir) = in_child(&name, temp.path(), path) else {
            return;
        };
        fake_shims(&dir);
        let sub = dir.join("x&mk&y");
        fs::rename(dir.join("git.cmd"), sub.join("git.cmd")).unwrap();
        let result = git_run(&text(&dir), GIT_WRITE_TIMEOUT, &["status"]);
        assert_nothing_ran(&dir, "git status", result);
        assert!(!sub.join("ran.txt").exists());
    }

    /// Go: `TestGitAndGhShimsStillRunWithPlainArguments`.
    #[test]
    fn git_and_gh_shims_still_run_with_plain_arguments() {
        with_shims("git_and_gh_shims_still_run_with_plain_arguments", |dir| {
            let cwd = text(dir);
            let args = ["commit", "-q", "-m", "Plain message, no metacharacters"];
            let out = git_run(&cwd, GIT_WRITE_TIMEOUT, &args).unwrap();
            assert!(out.contains("Plain message"), "{out}");
            let read = git_read(&cwd, 4096, &["rev-parse", "--verify", "HEAD"]).unwrap();
            let read = read.map(|out| out.text).unwrap_or_default();
            assert!(read.contains("rev-parse"), "{read}");
            let args = ["pr", "create", "--title", "Plain title", "--body", "plain"];
            let out = run_gh(&cwd, &args).unwrap();
            assert!(out.contains("Plain title"), "{out}");
            assert!(!dir.join("injected.txt").exists());
        });
    }
}
