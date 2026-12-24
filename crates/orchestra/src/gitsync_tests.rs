//! Each test names the Go test in `internal/gitsync` (`gitsync_test.go`) it matches.

use super::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A new empty temporary folder, removed when the test ends (Go: `t.TempDir`).
pub(super) struct TempDir(pub(super) PathBuf);

impl TempDir {
    pub(super) fn new() -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("orchestra-gitsync-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub(super) fn text(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Go: `TestParsePorcelainZKeepsFirstCharacterAndHandlesRenames`.
#[test]
fn parse_porcelain_z_keeps_first_character_and_handles_renames() {
    let out = " M src/app.py\0?? new file.txt\0R  renamed.go\0old.go\0A  added\0";
    assert_eq!(
        parse_porcelain_z(out),
        ["src/app.py", "new file.txt", "renamed.go", "added"]
    );
    assert!(parse_porcelain_z("").is_empty());
}

/// Extra: Go's byte rules for short entries and copies.
#[test]
fn parse_porcelain_z_skips_short_entries_and_copy_sources() {
    let out = "C  copy.txt\0orig.txt\0 M\0?? a\0";
    assert_eq!(parse_porcelain_z(out), ["copy.txt", "a"]);
}

/// Go: the test's `git` helper. Runs git in `dir` and fails the test if it fails.
pub(super) fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Go: `TestStatusAgainstARealRepository`.
#[test]
fn status_against_a_real_repository() {
    let repo = TempDir::new();
    git(&repo.0, &["init", "-q", "-b", "main"]);
    git(&repo.0, &["config", "user.email", "t@example.com"]);
    git(&repo.0, &["config", "user.name", "t"]);
    std::fs::write(repo.0.join("a.txt"), "1").unwrap();
    git(&repo.0, &["add", "."]);
    git(&repo.0, &["commit", "-q", "-m", "init"]);

    let mut e = Engine::new(repo.text());
    assert!(e.is_git_repo(), "not detected as a repo");
    let st = e.status();
    assert!(
        st.branch == "main" && st.is_clean && st.head_sha != "unknown",
        "{st:?}"
    );
    std::fs::write(repo.0.join("a.txt"), "2").unwrap();
    let st = e.status();
    assert!(
        !st.is_clean && st.changed_files == ["a.txt"],
        "modified file: {st:?}"
    );
    assert!(
        !e.fast_forward_branch("main", "main", "nowhere", &Route::default())
            && !e.last_error.is_empty(),
        "failed push must record its error"
    );
    let plain = TempDir::new();
    assert!(
        !Engine::new(plain.text()).is_git_repo(),
        "a plain folder is not a repo"
    );
}

/// Extra: a failed step records its error (Go: the end of
/// `TestStatusAgainstARealRepository`), and only the last 2000 characters are kept.
#[test]
fn failed_steps_record_their_error_and_errors_are_cut() {
    let repo = TempDir::new();
    git(&repo.0, &["init", "-q", "-b", "main"]);
    let mut e = Engine::new(repo.text());
    assert!(!e.fast_forward_branch("main", "main", "nowhere", &Route::default()));
    assert!(!e.last_error.is_empty());
    assert_eq!(
        last_chars(&"é".repeat(2500)).chars().count(),
        MAX_ERROR_CHARS
    );
    assert_eq!(last_chars("  short \n"), "short");
}

/// Go: `fakeGit` (`optionnames_test.go`). Puts a git that only appends its arguments to
/// calls.txt alone on `PATH`, in a child process (see `test_child`): returns its folder
/// there, and `None` in the parent once the child passed.
fn fake_git(test: &str) -> Option<PathBuf> {
    let temp = TempDir::new();
    let (name, body) = if cfg!(windows) {
        (
            "git.bat",
            "@echo %*>> \"%~dp0calls.txt\"\r\n@exit /b 0\r\n".to_owned(),
        )
    } else {
        let log = temp.0.join("calls.txt");
        (
            "git",
            format!("#!/bin/sh\necho \"$*\" >> \"{}\"\n", log.display()),
        )
    };
    std::fs::write(temp.0.join(name), body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(temp.0.join(name), std::fs::Permissions::from_mode(0o755))
            .unwrap();
    }
    // In the child this `temp` is a second, unused folder; the parent's is returned.
    crate::test_child::in_child(test, &temp.0, temp.0.clone().into_os_string())
}

/// The calls the fake git recorded, split into words as Go's `strings.Fields`.
fn calls(dir: &Path) -> Vec<String> {
    match std::fs::read_to_string(dir.join("calls.txt")) {
        Ok(data) => data
            .replace('\r', "")
            .split_whitespace()
            .map(str::to_owned)
            .collect(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => panic!("{err}"),
    }
}

type Step = fn(&mut Engine) -> bool;

/// Go: `TestGitStepsRefuseNamesThatGitWouldReadAsOptions`.
#[test]
fn git_steps_refuse_names_that_git_would_read_as_options() {
    let Some(dir) =
        fake_git("gitsync::tests::git_steps_refuse_names_that_git_would_read_as_options")
    else {
        return;
    };
    let steps: [(&str, Step); 15] = [
        (r#"Fetch("--upload-pack=...")"#, |e| {
            e.fetch(&Pin::by_name("--upload-pack=mk"))
        }),
        (r#"Fetch("-x")"#, |e| e.fetch(&Pin::by_name("-x"))),
        (r#"RebaseCommit(upstream "-xmk")"#, |e| {
            e.rebase_commit("c", "main", "-xmk").is_some()
        }),
        (r#"RebaseCommit(upstream "--exec")"#, |e| {
            e.rebase_commit("c", "main", "--exec=mk").is_some()
        }),
        (r#"FastForwardBranch(remote "-")"#, |e| {
            e.fast_forward_branch("dev", "main", "--receive-pack=mk", &Route::default())
        }),
        (r#"FastForwardBranch(source "-")"#, |e| {
            e.fast_forward_branch("dev", "--force", "origin", &Route::default())
        }),
        (r#"FastForwardBranch(target "-")"#, |e| {
            e.fast_forward_branch("-x", "main", "origin", &Route::default())
        }),
        (r#"FastForwardBranch(target "+")"#, |e| {
            e.fast_forward_branch("+main", "main", "origin", &Route::default())
        }),
        (r#"FastForwardBranch(target ":")"#, |e| {
            e.fast_forward_branch(":main", "main", "origin", &Route::default())
        }),
        (r#"FastForwardBranch(remote "")"#, |e| {
            e.fast_forward_branch("dev", "main", "", &Route::default())
        }),
        (r#"Fetch("")"#, |e| e.fetch(&Pin::by_name(""))),
        (r#"RebaseCommit(branch "+x")"#, |e| {
            e.rebase_commit("c", "+x", "origin/main").is_some()
        }),
        (r#"FastForwardBranch(source "+")"#, |e| {
            e.fast_forward_branch("dev", "+main", "origin", &Route::default())
        }),
        (r#"FastForwardBranch(source "")"#, |e| {
            e.fast_forward_branch("dev", "", "origin", &Route::default())
        }),
        (r#"FastForwardBranch(source ":")"#, |e| {
            e.fast_forward_branch("dev", ":x", "origin", &Route::default())
        }),
    ];
    for (name, step) in steps {
        let root = TempDir::new();
        let mut e = Engine::new(root.text());
        assert!(!step(&mut e), "{name}: accepted");
        assert!(
            e.last_error.starts_with("refusing ") && e.last_error.contains(" name "),
            "{name}: last_error {:?} does not explain the refusal",
            e.last_error
        );
        let got = calls(&dir);
        assert!(got.is_empty(), "{name}: git ran: {got:?}");
    }
}

/// Go: `TestNameErrorTexts`.
#[test]
fn name_error_texts() {
    for (value, text) in [
        (
            "-x",
            r#"refusing branch name "-x": it starts with "-", so git would read it as an option"#,
        ),
        (
            "+main",
            r#"refusing branch name "+main": it starts with "+", so git would read it as a force-push refspec"#,
        ),
        (
            ":main",
            r#"refusing branch name ":main": it starts with ":", so git would read it as a delete refspec"#,
        ),
        ("", r#"refusing branch name "": it is empty"#),
        ("main", ""),
        ("a-+:b", ""),
    ] {
        assert_eq!(name_error("branch", value), text, "{value:?}");
    }
}

/// Go: `TestGitStepsStillRunWithNormalNames`.
#[test]
fn git_steps_still_run_with_normal_names() {
    let Some(dir) = fake_git("gitsync::tests::git_steps_still_run_with_normal_names") else {
        return;
    };
    let root = TempDir::new();
    let mut e = Engine::new(root.text());
    assert!(
        e.fetch(&Pin::by_name("origin"))
            && e.fast_forward_branch("dev", "main", "origin", &Route::default())
            && e.fast_forward_branch("feature/x-1", "0a1b2c", "my-remote", &Route::default()),
        "a normal name was refused: {:?}",
        e.last_error
    );
    assert_eq!(
        calls(&dir).join(" "),
        "fetch origin --prune push origin main:refs/heads/dev push my-remote \
         0a1b2c:refs/heads/feature/x-1"
    );
}
