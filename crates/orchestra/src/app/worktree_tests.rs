//! Session worktrees. Go tests cover these through the manager
//! (`internal/app/review_test.go`); the texts here were measured with Go 1.27.2 on
//! `createWorktree`, `removeWorktree` and `SessionDiff` directly.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::*;
use crate::app::gitread::tests::have_git;
use crate::app::test_dir::TestDir;

/// Runs a test's own git, with a fixed identity and no system settings.
pub(crate) fn git(dir: &Path, args: &[&str]) -> String {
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

/// Go's `writeFile`: Git for Windows marks a worktree's `.git` file hidden, and
/// Windows refuses to overwrite a hidden file in place, but deleting it first works.
pub(crate) fn write_file(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let _ = fs::remove_file(path);
    fs::write(path, text).unwrap();
}

/// A project with one commit (`greeting.txt`), on branch `main`.
pub(crate) fn git_project(dir: &Path) -> PathBuf {
    let project = dir.join("project");
    fs::create_dir_all(&project).unwrap();
    git(&project, &["init", "-q", "-b", "main"]);
    // Go's fixture sets GIT_CONFIG_NOSYSTEM with t.Setenv, so the app's own git calls
    // skip Git for Windows' system `core.autocrlf=true` too. Rust can't set the
    // process environment (that needs `unsafe`), so the repository turns it off
    // instead; worktrees share this setting.
    git(&project, &["config", "core.autocrlf", "false"]);
    // Likewise Go's fixture gives the app's own commits and merges an identity in the
    // environment; here it is the repository's. No signing with the machine's key.
    git(&project, &["config", "user.name", "Test"]);
    git(&project, &["config", "user.email", "test@example.com"]);
    git(&project, &["config", "commit.gpgsign", "false"]);
    write_file(&project.join("greeting.txt"), "hello\n");
    git(&project, &["add", "."]);
    git(&project, &["commit", "-q", "-m", "first"]);
    project
}

struct Layout {
    project: String,
    data: String,
    _dir: TestDir,
}

fn layout(name: &str) -> Option<Layout> {
    if !have_git(name) {
        return None;
    }
    let dir = TestDir::new(&format!("worktree-{name}"));
    let project = git_project(dir.path());
    let data = dir.path().join("data");
    Some(Layout {
        project: project.to_string_lossy().into_owned(),
        data: data.to_string_lossy().into_owned(),
        _dir: dir,
    })
}

fn no_log(_: &str) {}

fn api_text(err: &ApiError) -> (&'static str, String) {
    match err {
        ApiError::Request(m) => ("request", m.clone()),
        ApiError::Conflict(m) => ("conflict", m.clone()),
        other => ("other", format!("{other:?}")),
    }
}

/// Go: `TestIsolatedSessionsGetSeparateWorktreesOutsideTheProject` (the worktree
/// part): `<data>/worktrees/<pid>/<id>` on branch `orchestra/<id>`, from the base, with
/// a runtime folder that ignores itself.
#[test]
fn create_worktree_checks_out_the_base_on_its_own_branch() {
    let Some(l) = layout("create_worktree_checks_out_the_base_on_its_own_branch") else {
        return;
    };
    let head = git(l.project.as_ref(), &["rev-parse", "HEAD"]);
    let (path, branch) = create_worktree(&l.project, &l.data, "p1", &head, &no_log).unwrap();
    let id = gopath::base(Style::NATIVE, &path);
    assert_eq!(id.len(), 8, "{path}");
    let root = worktree_root(&l.data);
    assert_eq!(
        path,
        gopath::join(
            Style::NATIVE,
            &gopath::join(Style::NATIVE, &root, "p1"),
            &id
        )
    );
    assert_eq!(branch, format!("orchestra/{id}"));
    let wt = Path::new(&path);
    assert_eq!(git(wt, &["rev-parse", "--abbrev-ref", "HEAD"]), branch);
    assert_eq!(
        fs::read_to_string(wt.join("greeting.txt")).unwrap(),
        "hello\n"
    );
    assert!(wt.join(".orchestra").is_dir());
    assert_eq!(git(wt, &["status", "--porcelain"]), "");
    let (other, _) = create_worktree(&l.project, &l.data, "p1", &head, &no_log).unwrap();
    assert_ne!(other, path);
}

/// Go texts for a base git refuses and a data folder that overlaps the project.
#[test]
fn create_worktree_refuses_like_go() {
    let Some(l) = layout("create_worktree_refuses_like_go") else {
        return;
    };
    let err = create_worktree(&l.project, &l.data, "p1", "nope", &no_log).unwrap_err();
    assert_eq!(
        api_text(&err),
        (
            "request",
            "Could not create the session worktree: fatal: invalid reference: nope".to_owned()
        )
    );
    // `--end-of-options`: a base that looks like an option is still a base.
    let err = create_worktree(&l.project, &l.data, "p1", "--detach", &no_log).unwrap_err();
    assert_eq!(
        api_text(&err),
        (
            "request",
            "Could not create the session worktree: fatal: invalid reference: --detach".to_owned()
        )
    );
    let err = create_worktree(&l.project, &l.project, "p1", "HEAD", &no_log).unwrap_err();
    assert_eq!(
        api_text(&err),
        (
            "request",
            "Orchestra's data folder overlaps the project; isolated sessions need it outside the project"
                .to_owned()
        )
    );
    assert!(!Path::new(&worktree_root(&l.project)).exists());
}

/// A fresh worktree opens; its pinned git reads the worktree.
#[test]
fn session_repo_opens_a_worktree_git_made() {
    let Some(l) = layout("session_repo_opens_a_worktree_git_made") else {
        return;
    };
    let (path, branch) = create_worktree(&l.project, &l.data, "p1", "HEAD", &no_log).unwrap();
    let repo = SessionRepo::open(&l.project, &path).unwrap();
    assert_eq!(repo.branch, branch);
    assert_eq!(repo.worktree, path);
    let [dir, tree] = repo.args();
    assert!(dir.starts_with("--git-dir=") && dir.ends_with(&gopath::base(Style::NATIVE, &path)));
    assert_eq!(tree, format!("--work-tree={path}"));
    let head = repo.git(GIT_TIMEOUT, &["symbolic-ref", "HEAD"]).unwrap();
    assert_eq!(head.trim(), format!("refs/heads/{branch}"));
}

/// Go: `TestForgedGitLinkInWorktreeIsRefused` and
/// `TestDiscardStillWorksAfterTheGitLinkWasForged` (the link checks): a `.git` that
/// points elsewhere, is a folder, is a link, is too big, or is gone is refused with
/// Go's conflict.
#[test]
fn session_repo_refuses_a_changed_link() {
    let Some(l) = layout("session_repo_refuses_a_changed_link") else {
        return;
    };
    let forged = |path: &str| {
        let err = SessionRepo::open(&l.project, path).unwrap_err();
        assert_eq!(
            api_text(&err),
            ("conflict", FORGED_LINK.to_owned()),
            "{path}"
        );
    };
    let fresh = || {
        create_worktree(&l.project, &l.data, "p1", "HEAD", &no_log)
            .unwrap()
            .0
    };

    let path = fresh();
    write_file(&Path::new(&path).join(".git"), "gitdir: elsewhere\n");
    forged(&path);

    let path = fresh();
    let link = Path::new(&path).join(".git");
    let text = fs::read_to_string(&link).unwrap();
    write_file(&link, &format!("{text}{}", " ".repeat(5000)));
    forged(&path);

    let path = fresh();
    fs::remove_file(Path::new(&path).join(".git")).unwrap();
    fs::create_dir(Path::new(&path).join(".git")).unwrap();
    forged(&path);

    let path = fresh();
    fs::remove_dir_all(&path).unwrap();
    forged(&path);

    // The admin folder must point back at this worktree.
    let (a, b) = (fresh(), fresh());
    let link_b = fs::read_to_string(Path::new(&b).join(".git")).unwrap();
    write_file(&Path::new(&a).join(".git"), &link_b);
    forged(&a);

    #[cfg(unix)]
    {
        let path = fresh();
        let link = Path::new(&path).join(".git");
        let real = Path::new(&path).join("real-link");
        fs::rename(&link, &real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        forged(&path);
    }
}

/// `gitdir_of`: a `gitdir:` line or a bare path, relative to the file's folder.
#[test]
fn gitdir_reads_relative_and_bare_paths() {
    let dir = TestDir::new("worktree-gitdir");
    let base = dir.path().to_string_lossy().into_owned();
    let file = dir.path().join("link");
    write_file(&file, "gitdir: sub/../admin\n");
    let file_s = file.to_string_lossy().into_owned();
    assert_eq!(
        gitdir_of(&file_s),
        gopath::join(Style::NATIVE, &base, "admin")
    );
    write_file(&file, "  other  \n");
    assert_eq!(
        gitdir_of(&file_s),
        gopath::join(Style::NATIVE, &base, "other")
    );
    write_file(&file, "gitdir:   \n");
    assert_eq!(gitdir_of(&file_s), "");
    write_file(&file, &"x".repeat(4097));
    assert_eq!(gitdir_of(&file_s), "");
    assert_eq!(gitdir_of(&format!("{file_s}-missing")), "");
}

/// Go: `TestDiscardStillWorksAfterTheGitLinkWasForged` (the removal): git refuses a
/// forged worktree, and the error is reported; `damaged` deletes the folder inside
/// the worktrees folder. The texts are Go's.
#[test]
fn remove_worktree_reports_or_deletes_a_damaged_folder() {
    let Some(l) = layout("remove_worktree_reports_or_deletes_a_damaged_folder") else {
        return;
    };
    let root = worktree_root(&l.data);
    let (path, branch) = create_worktree(&l.project, &l.data, "p1", "HEAD", &no_log).unwrap();
    write_file(&Path::new(&path).join(".git"), "gitdir: elsewhere\n");
    let err = remove_worktree(&l.project, &root, &path, &branch, true, false).unwrap_err();
    // Git's own texts, joined as Go joins them. Git's error code varies by version,
    // and Git for Windows spells paths with `/`.
    if cfg!(unix) {
        let (head, tail) = err.split_once("; ").unwrap();
        assert!(
            head.starts_with(&format!(
                "fatal: validation failed, cannot remove working tree: '{path}/.git' is not a .git file, error code "
            )),
            "{err}"
        );
        assert_eq!(
            tail,
            format!("error: cannot delete branch '{branch}' used by worktree at '{path}'")
        );
    }
    assert!(Path::new(&path).exists());
    remove_worktree(&l.project, &root, &path, &branch, true, true).unwrap();
    assert!(!Path::new(&path).exists());
    assert_eq!(
        git(l.project.as_ref(), &["branch", "--list", "orchestra/*"]),
        ""
    );
}

/// A clean worktree goes without `force`; its merged branch with it.
#[test]
fn remove_worktree_without_force_keeps_unmerged_work() {
    let Some(l) = layout("remove_worktree_without_force_keeps_unmerged_work") else {
        return;
    };
    let root = worktree_root(&l.data);
    let (path, branch) = create_worktree(&l.project, &l.data, "p1", "HEAD", &no_log).unwrap();
    write_file(&Path::new(&path).join("greeting.txt"), "changed\n");
    assert!(remove_worktree(&l.project, &root, &path, &branch, false, false).is_err());
    assert!(Path::new(&path).exists());
    git(Path::new(&path), &["checkout", "--", "greeting.txt"]);
    // The runtime folder ignores itself, so it doesn't count as a change.
    remove_worktree(&l.project, &root, &path, &branch, false, false).unwrap();
    assert!(!Path::new(&path).exists());
    assert_eq!(git(l.project.as_ref(), &["branch", "--list", &branch]), "");
}

/// Go's `sameFolder`: cleaned, case-folded where the OS folds.
#[test]
fn same_folder_compares_cleaned_paths() {
    let sep = std::path::MAIN_SEPARATOR;
    assert!(same_folder(
        &format!("a{sep}b{sep}"),
        &format!("a{sep}x{sep}..{sep}b")
    ));
    assert!(!same_folder("a", "b"));
}

/// Go's `removeWorktree` guard: `damaged` deletes a folder git refuses only inside the
/// worktrees folder, never the worktrees folder itself or anything outside it; git's
/// error is reported instead (security review, PR 3D-1).
#[test]
fn damaged_deletes_only_inside_the_worktrees_folder() {
    let Some(l) = layout("damaged_deletes_only_inside_the_worktrees_folder") else {
        return;
    };
    let root = worktree_root(&l.data);
    fs::create_dir_all(&root).unwrap();
    // Not a worktree at all, so git refuses each one.
    let outside = Path::new(&l.data).join("outside");
    fs::create_dir_all(&outside).unwrap();
    write_file(&outside.join("keep.txt"), "keep\n");
    let outside = outside.to_string_lossy().into_owned();
    for path in [outside.as_str(), root.as_str()] {
        let err = remove_worktree(&l.project, &root, path, "", true, true).unwrap_err();
        assert!(err.starts_with("fatal: "), "{err}");
        assert!(Path::new(path).exists(), "{path} was deleted");
    }
    assert!(Path::new(&outside).join("keep.txt").exists());
    // Inside: a plain file where the worktree was is removed, as `os.RemoveAll` does.
    let file = gopath::join(Style::NATIVE, &root, "stray");
    write_file(Path::new(&file), "x");
    remove_worktree(&l.project, &root, &file, "", true, true).unwrap();
    assert!(!Path::new(&file).exists());
}

/// Go's `createWorktree`: when the runtime folder can't be made (the base commits a
/// `.orchestra` file), the worktree and its branch are removed and the lock's error
/// is returned.
#[test]
fn a_worktree_whose_runtime_folder_fails_is_removed() {
    let Some(l) = layout("a_worktree_whose_runtime_folder_fails_is_removed") else {
        return;
    };
    let project = Path::new(&l.project);
    write_file(&project.join(".orchestra"), "not a folder\n");
    git(project, &["add", ".orchestra"]);
    git(project, &["commit", "-q", "-m", "runtime file"]);
    let err = create_worktree(&l.project, &l.data, "p1", "HEAD", &no_log).unwrap_err();
    assert_eq!(
        api_text(&err),
        (
            "conflict",
            "The folder's .orchestra entry is not a plain folder; remove it and try again"
                .to_owned()
        )
    );
    let folder = Path::new(&worktree_root(&l.data)).join("p1");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
    assert_eq!(git(project, &["branch", "--list", "orchestra/*"]), "");
}

/// Go's `changedPaths`: Orchestra's own runtime folder is never the user's uncommitted
/// work, also when an agent deleted the `.gitignore` that hides it. A name that only
/// starts the same is.
#[test]
fn changed_paths_leaves_out_the_runtime_folder() {
    let answer =
        "?? .orchestra/writer.lock\0?? .orchestra\0?? .orchestra-notes\0 M src/.orchestra/x\0";
    let git = |_: Duration, _: &[&str]| Ok(answer.to_owned());
    let want = vec![".orchestra-notes".to_owned(), "src/.orchestra/x".to_owned()];
    assert_eq!(changed_paths(&git), Ok(want));
}
