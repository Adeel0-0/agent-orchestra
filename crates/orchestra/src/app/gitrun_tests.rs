//! Go: `internal/app/review_test.go` (`TestGitErrorsHideCredentialsInURLs`) and the
//! `gitRun` behaviour the review tests rely on. Expected texts were printed by Go
//! (go1.27.2).

use std::fs;
use std::process::Command;

use super::*;
use crate::app::gitread::tests::have_git;
use crate::app::test_dir::TestDir;

/// Go: TestGitErrorsHideCredentialsInURLs, plus more inputs run through Go's regexp.
#[test]
fn git_errors_hide_credentials_in_urls() {
    let text = git_error_text(
        &["push"],
        "fatal: unable to access 'https://user:ghp_secret@github.com/x/y.git/': 403\n",
        "exit status 128",
    );
    assert!(!text.contains("ghp_secret"), "{text}");
    assert!(text.contains("https://github.com/x/y.git"), "{text}");
    let cases = [
        (
            "a https://u@h and ssh://git:pw@host:22/x and http://@h",
            "a https://h and ssh://host:22/x and http://@h",
        ),
        (
            "xhttps://u:p@h 9http://u@h git+ssh://me@host",
            "xhttps://h 9http://h git+ssh://host",
        ),
        (
            "https://u@ http://a b@c ftp://a/b@c https://a\tb@c",
            "https:// http://a b@c ftp://a/b@c https://a\tb@c",
        ),
        ("https://é@h https://u@v@w", "https://h https://v@w"),
        (
            "http://u@h:1@x https://://u@h",
            "http://h:1@x https://://u@h",
        ),
    ];
    for (input, want) in cases {
        assert_eq!(hide_url_userinfo(input), want, "{input}");
    }
}

/// Go's `lastLine` and the fallback text when git printed nothing.
#[test]
fn errors_show_the_last_line_git_printed() {
    for (input, want) in [
        ("a\nb\n\n", "b"),
        ("  \n x \n  \n", "x"),
        ("", ""),
        ("one", "one"),
        ("a\r\nb\r\n", "b"),
    ] {
        assert_eq!(last_line(input), want, "{input:?}");
    }
    assert_eq!(
        git_error_text(&["worktree", "add"], " \n", "exit status 1"),
        "git worktree failed: exit status 1"
    );
}

/// Go's `time.Duration` text in the timeout message.
#[test]
fn durations_read_like_go() {
    let texts: Vec<String> = [10, 120, 3600, 0, 90]
        .into_iter()
        .map(|s| go_seconds(Duration::from_secs(s)))
        .collect();
    assert_eq!(texts, ["10s", "2m0s", "1h0m0s", "0s", "1m30s"]);
}

/// An argument with a NUL byte can't be passed to a program: Go's `EINVAL` text (seen
/// in `TestAppReviewMatches`, "commit NUL").
#[test]
fn a_nul_byte_is_go_s_invalid_argument() {
    if !have_git("a_nul_byte_is_go_s_invalid_argument") {
        return;
    }
    let err = git_run(".", GIT_TIMEOUT, &["log", "a\0b"]).unwrap_err();
    let text = err.to_string();
    assert!(text.starts_with("git log failed: fork/exec "), "{text}");
    assert!(text.ends_with(": invalid argument"), "{text}");
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A repository with one commit and a pre-commit hook that leaves a marker.
fn hooked_repo(dir: &TestDir) -> (std::path::PathBuf, std::path::PathBuf) {
    let repo = dir.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.name", "Test"]);
    git(&repo, &["config", "user.email", "test@example.com"]);
    fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    let marker = dir.path().join("hook-ran");
    let hooks = repo.join("hooks");
    fs::create_dir_all(&hooks).unwrap();
    let script = format!(
        "#!/bin/sh\necho ran > \"{}\"\n",
        marker.to_string_lossy().replace('\\', "/")
    );
    fs::write(hooks.join("pre-commit"), script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(hooks.join("pre-commit"), fs::Permissions::from_mode(0o755)).unwrap();
    }
    git(&repo, &["config", "core.hooksPath", "hooks"]);
    (repo, marker)
}

/// Go's `noHooks`: a hook the repository names never runs.
#[test]
fn git_run_never_runs_hooks() {
    if !have_git("git_run_never_runs_hooks") {
        return;
    }
    let dir = TestDir::new("gitrun-hooks");
    let (repo, marker) = hooked_repo(&dir);
    let cwd = repo.to_string_lossy().into_owned();
    fs::write(repo.join("a.txt"), "two\n").unwrap();
    git_run(
        &cwd,
        GIT_WRITE_TIMEOUT,
        &["commit", "-q", "-am", "by orchestra"],
    )
    .unwrap();
    assert!(!marker.exists(), "a hook ran under git_run");
    // The same hook runs under plain git, so the test would see it.
    fs::write(repo.join("a.txt"), "three\n").unwrap();
    git(&repo, &["commit", "-q", "-am", "plain"]);
    assert!(marker.exists(), "test setup: the hook never runs");
}

/// Output on success; a failure is the last line git printed, a plain (500) error.
#[test]
fn git_run_returns_output_or_the_last_error_line() {
    if !have_git("git_run_returns_output_or_the_last_error_line") {
        return;
    }
    let dir = TestDir::new("gitrun-output");
    let (repo, _) = hooked_repo(&dir);
    let cwd = repo.to_string_lossy().into_owned();
    let head = git_run(&cwd, GIT_TIMEOUT, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap();
    assert_eq!(head, "main\n");
    let err = git_run(&cwd, GIT_TIMEOUT, &["rev-parse", "--verify", "no-such-ref"]).unwrap_err();
    assert_eq!(
        err,
        GitRunError::Failed("fatal: Needed a single revision".to_owned())
    );
    assert_eq!(
        ApiError::from(err),
        ApiError::Internal("fatal: Needed a single revision".to_owned())
    );
}

/// Go: the timeout is a conflict naming the subcommand and the time.
#[test]
fn git_run_times_out_as_a_conflict() {
    if !have_git("git_run_times_out_as_a_conflict") {
        return;
    }
    let dir = TestDir::new("gitrun-timeout");
    fs::create_dir_all(dir.path()).unwrap();
    let err = git_run(
        &dir.path().to_string_lossy(),
        Duration::ZERO,
        &["--no-optional-locks", "status"],
    )
    .unwrap_err();
    assert_eq!(
        err,
        GitRunError::Api(ApiError::Conflict(
            "git status timed out after 0s".to_owned()
        ))
    );
}

/// Go's `gitRun` checks its context after `cmd.Run`, and `Start` refuses a context
/// that has already ended: with no time left git never starts, and the result is the
/// timeout however git would have ended. Measured with Go 1.27.2: three runs in a
/// missing folder, and `init -q made`, all give `git <subcommand> timed out after 0s`
/// and nothing is made. (Go also gives the timeout, not `git is not installed`, when
/// git isn't on PATH; that case needs a changed PATH, which a Rust test can't set.)
#[test]
fn no_time_left_is_a_timeout_and_git_never_starts() {
    if !have_git("no_time_left_is_a_timeout_and_git_never_starts") {
        return;
    }
    let dir = TestDir::new("gitrun-no-time");
    fs::create_dir_all(dir.path()).unwrap();
    let missing = dir.path().join("missing");
    for _ in 0..100 {
        let err = git_run(&missing.to_string_lossy(), Duration::ZERO, &["status"]).unwrap_err();
        assert_eq!(
            err,
            GitRunError::Api(ApiError::Conflict(
                "git status timed out after 0s".to_owned()
            ))
        );
    }
    for _ in 0..20 {
        let err = git_run(
            &dir.path().to_string_lossy(),
            Duration::ZERO,
            &["init", "-q", "made"],
        )
        .unwrap_err();
        assert_eq!(
            err,
            GitRunError::Api(ApiError::Conflict("git init timed out after 0s".to_owned()))
        );
        assert!(!dir.path().join("made").exists(), "git started");
    }
}

/// Go: `TestGitDiffDrainsLargeOutputAndReportsExplicitCap` (`gitRead`, used by the
/// diff): a large diff is read whole, a capped one is cut and marked, a repository's
/// fsmonitor hook never runs, and a failing command gives no output.
#[test]
fn git_diff_drains_large_output_and_reports_explicit_cap() {
    use crate::app::gitread::git_read;
    if !have_git("git_diff_drains_large_output_and_reports_explicit_cap") {
        return;
    }
    let dir = TestDir::new("gitrun-drain");
    let project = dir.path().join("project");
    fs::create_dir_all(&project).unwrap();
    git(&project, &["init", "-q"]);
    fs::write(project.join("source.txt"), "old\n").unwrap();
    git(&project, &["add", "source.txt"]);
    git(&project, &["commit", "-q", "-m", "fixture"]);
    let commit = git(&project, &["rev-parse", "HEAD"]);
    let big: String = (0..20000).map(|i| format!("line-{i:06}\n")).collect();
    fs::write(project.join("source.txt"), big).unwrap();
    let cwd = project.to_string_lossy();
    let diff = ["diff", "--no-ext-diff", "--no-textconv", &commit, "--"];
    let out = git_read(&cwd, GIT_OUTPUT_LIMIT, &diff).unwrap().unwrap();
    assert!(!out.truncated && out.text.contains("+line-019999"));
    let out = git_read(&cwd, 2000, &diff).unwrap().unwrap();
    assert!(out.truncated && out.text.len() <= 2000);
    let hook = project.join(".git").join("fsmonitor-hook");
    fs::write(
        &hook,
        "#!/bin/sh\nprintf bad > fsmonitor-executed.txt\nprintf \"\\000\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let hook_path = hook.to_string_lossy().replace('\\', "/");
    git(&project, &["config", "core.fsmonitor", &hook_path]);
    git_read(&cwd, GIT_OUTPUT_LIMIT, &diff).unwrap();
    assert!(
        !project.join("fsmonitor-executed.txt").exists(),
        "diff executed a repository hook"
    );
    let failing = git_read(&cwd, GIT_OUTPUT_LIMIT, &["diff", "no-such-base", "--"]).unwrap();
    assert!(failing.is_none(), "failing git command returned output");
}

/// Hiding credentials stays linear, as Go's RE2 is: a 64 KiB stderr line of scheme
/// characters with no `://` (security review, PR 3D-1).
#[test]
fn hiding_credentials_is_linear() {
    let long = "a".repeat(64 * 1024);
    let started = std::time::Instant::now();
    assert_eq!(hide_url_userinfo(&long), long);
    let tail = format!("{long}x://u:p@host and http://k@h");
    assert_eq!(
        hide_url_userinfo(&tail),
        format!("{long}x://host and http://h")
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}
