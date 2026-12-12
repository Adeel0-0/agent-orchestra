//! Isolated sessions' git worktrees (Go: `internal/app/worktree.go`): creating and
//! removing them, and addressing one without trusting anything inside it.
//!
//! A worktree lives in Orchestra's data folder, never inside the project, so agents in
//! different sessions can't see each other's files. Its branch is `orchestra/<id>`.

use std::fs;
use std::path::Path;
use std::time::Duration;

use orchestra_platform::find;
use orchestra_platform::gopath::{self, Style};

use super::ApiError;
use super::gitrun::{GIT_TIMEOUT, GIT_WRITE_TIMEOUT, GitRunError, git_run};
use super::manager::{open_runtime_lock, overlaps, within};
use crate::core::model::random_hex;
use crate::gitsync::parse_porcelain_z;
use crate::store::normcase;
use crate::tools::goos::go_text;

/// Go's `branchPrefix`.
pub(crate) const BRANCH_PREFIX: &str = "orchestra/";
/// Go's `worktreesDir`.
const WORKTREES_DIR: &str = "worktrees";
/// The largest `.git` link or `gitdir` file read (Go: 4096 bytes).
const MAX_LINK_FILE: u64 = 4096;

/// Go's `errForgedLink`.
pub(crate) const FORGED_LINK: &str = "The session worktree's .git link was changed, so Orchestra will not run git there. Discard the session.";

/// Where isolated sessions live (Go: `worktreeRoot`).
pub(crate) fn worktree_root(data_root: &str) -> String {
    gopath::join(Style::NATIVE, data_root, WORKTREES_DIR)
}

/// Checks `base` out on a new `orchestra/<id>` branch in a fresh folder under the data
/// folder, and makes its `.orchestra` runtime folder ignore itself (Go:
/// `createWorktree`). Returns the folder and the branch.
///
/// # Errors
///
/// A 400 when the data folder overlaps the project or git can't make the worktree; the
/// runtime lock's own errors; a 500 when the parent folder can't be made.
pub(crate) fn create_worktree(
    project: &str,
    data_root: &str,
    project_id: &str,
    base: &str,
    log: &dyn Fn(&str),
) -> Result<(String, String), ApiError> {
    let root = worktree_root(data_root);
    if overlaps(&root, project) {
        return Err(ApiError::Request(
            "Orchestra's data folder overlaps the project; isolated sessions need it outside the project"
                .to_owned(),
        ));
    }
    let id = random_hex(4);
    let path = gopath::join(
        Style::NATIVE,
        &gopath::join(Style::NATIVE, &root, project_id),
        &id,
    );
    let branch = format!("{BRANCH_PREFIX}{id}");
    let parent = gopath::dir(Style::NATIVE, &path);
    make_private_dirs(&parent)
        .map_err(|err| ApiError::Internal(format!("mkdir {parent}: {}", go_text(&err))))?;
    let args = [
        "worktree",
        "add",
        "-b",
        &branch,
        "--end-of-options",
        &path,
        base,
    ];
    if let Err(err) = git_run(project, GIT_WRITE_TIMEOUT, &args) {
        return Err(ApiError::Request(format!(
            "Could not create the session worktree: {err}"
        )));
    }
    if let Err(err) = open_runtime_lock(&path, log) {
        // Go ignores this result too.
        let _ = remove_worktree(project, &root, &path, &branch, true, false);
        return Err(err);
    }
    Ok((path, branch))
}

/// Go's `os.MkdirAll(dir, 0o700)`.
fn make_private_dirs(dir: &str) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

/// Deletes a session worktree and its branch (Go: `removeWorktree`). `force` also
/// deletes uncommitted work and an unmerged branch; without it the branch must already
/// be merged. `damaged` allows deleting the folder directly when git can't (the agent
/// changed its `.git` link), and only inside Orchestra's worktrees folder; any other
/// git failure is reported, never worked around.
///
/// # Errors
///
/// The failures, joined with `; `.
pub(crate) fn remove_worktree(
    project: &str,
    root: &str,
    path: &str,
    branch: &str,
    force: bool,
    damaged: bool,
) -> Result<(), String> {
    let mut errs = Vec::new();
    if fs::symlink_metadata(path).is_ok() {
        let args: &[&str] = if force {
            &["worktree", "remove", "--force", "--end-of-options", path]
        } else {
            &["worktree", "remove", "--end-of-options", path]
        };
        if let Err(err) = git_run(project, GIT_WRITE_TIMEOUT, args) {
            if damaged && within(path, root) && !same_folder(path, root) {
                if let Err(rm) = go_remove_all(path) {
                    errs.push(go_remove_all_text(path, &rm));
                }
            } else {
                errs.push(err.to_string());
            }
        }
    }
    let _ = git_run(project, GIT_WRITE_TIMEOUT, &["worktree", "prune"]);
    if !branch.is_empty() {
        let flag = if force { "-D" } else { "-d" };
        if let Err(err) = git_run(
            project,
            GIT_WRITE_TIMEOUT,
            &["branch", flag, "--end-of-options", branch],
        ) {
            errs.push(err.to_string());
        }
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs.join("; "))
    }
}

/// Go's `os.RemoveAll`: a folder goes with everything in it, without following links;
/// any other entry is removed itself; a missing path is no error.
fn go_remove_all(path: &str) -> std::io::Result<()> {
    let result = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        // Go's `os.Remove`: a file, else an empty folder or a Windows folder link.
        Ok(_) => fs::remove_file(path).or_else(|err| fs::remove_dir(path).map_err(|_| err)),
        Err(err) => Err(err),
    };
    match result {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// The text of a failed `os.RemoveAll`, as Go's `*PathError` prints it. Go names the
/// entry that failed; this names the worktree (see `docs/rust/PORTING.md`).
fn go_remove_all_text(path: &str, err: &std::io::Error) -> String {
    let op = if cfg!(windows) { "remove" } else { "unlinkat" };
    format!("{op} {path}: {}", go_text(err))
}

/// Go's `sameFolder`.
fn same_folder(a: &str, b: &str) -> bool {
    normcase(&gopath::clean(Style::NATIVE, a)) == normcase(&gopath::clean(Style::NATIVE, b))
}

/// An isolated session's worktree, addressed without trusting anything inside it
/// (Go: `sessionRepo`): the repository is the project's, the worktree's admin folder
/// is derived from the stored path, and the branch is the one Orchestra created.
#[derive(Debug, Clone)]
pub(crate) struct SessionRepo {
    /// The session's worktree.
    pub(crate) worktree: String,
    /// `<project common git dir>/worktrees/<id>`.
    pub(crate) admin: String,
    /// `orchestra/<id>`.
    pub(crate) branch: String,
}

impl SessionRepo {
    /// Go's `openSessionRepo`: the worktree's `.git` must be the plain file git wrote,
    /// pointing at the admin folder, and the admin folder must point back at it.
    ///
    /// # Errors
    ///
    /// A 409 ([`FORGED_LINK`]) when the link was changed; git's own errors when the
    /// project's repository can't be read.
    pub(crate) fn open(project: &str, worktree: &str) -> Result<Self, ApiError> {
        let common = git_run(
            project,
            GIT_TIMEOUT,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        let id = gopath::base(Style::NATIVE, worktree);
        let admin = gopath::join(
            Style::NATIVE,
            &gopath::join(Style::NATIVE, common.trim(), "worktrees"),
            &id,
        );
        let repo = Self {
            worktree: worktree.to_owned(),
            admin,
            branch: format!("{BRANCH_PREFIX}{id}"),
        };
        let link = gopath::join(Style::NATIVE, worktree, ".git");
        let plain = fs::symlink_metadata(&link)
            .is_ok_and(|m| m.file_type().is_file() && m.len() <= MAX_LINK_FILE);
        let gitdir = gopath::join(Style::NATIVE, &repo.admin, "gitdir");
        if !plain
            || !same_path(&gitdir_of(&link), &repo.admin)
            || !same_path(&gitdir_of(&gitdir), &link)
        {
            return Err(ApiError::Conflict(FORGED_LINK.to_owned()));
        }
        Ok(repo)
    }

    /// The global options that pin git to this worktree's repository (Go: `args`).
    pub(crate) fn args(&self) -> [String; 2] {
        [
            format!("--git-dir={}", self.admin),
            format!("--work-tree={}", self.worktree),
        ]
    }

    /// Runs git in the worktree, pinned to its repository (Go: `git`).
    pub(crate) fn git(&self, timeout: Duration, args: &[&str]) -> Result<String, GitRunError> {
        let pin = self.args();
        let mut all: Vec<&str> = pin.iter().map(String::as_str).collect();
        all.extend_from_slice(args);
        git_run(&self.worktree, timeout, &all)
    }

    /// Refuses a worktree the agent switched to another branch (Go: `onBranch`).
    ///
    /// # Errors
    ///
    /// A 409 when `HEAD` isn't the session's branch, or can't be read.
    pub(crate) fn on_branch(&self) -> Result<(), ApiError> {
        let want = format!("refs/heads/{}", self.branch);
        match self.git(GIT_TIMEOUT, &["symbolic-ref", "-q", "HEAD"]) {
            Ok(head) if head.trim() == want => Ok(()),
            _ => Err(ApiError::Conflict(format!(
                "The session worktree is no longer on its branch {}; switch it back or discard the session",
                self.branch
            ))),
        }
    }
}

/// Runs one git command in a fixed repository (Go: `gitFn`): [`project_git`]'s, or a
/// closure over [`SessionRepo::git`].
pub(crate) type GitFn<'a> = dyn Fn(Duration, &[&str]) -> Result<String, GitRunError> + 'a;

/// Git in the project folder, which belongs to the user (Go: `projectGit`).
pub(crate) fn project_git(
    project: &str,
) -> impl Fn(Duration, &[&str]) -> Result<String, GitRunError> + '_ {
    move |timeout, args| git_run(project, timeout, args)
}

/// The checked-out branch's name, or `HEAD` when detached (Go: `currentBranch`).
///
/// # Errors
///
/// Git's failure, for example in a repository without commits.
pub(crate) fn current_branch(git: &GitFn<'_>) -> Result<String, GitRunError> {
    let out = git(GIT_TIMEOUT, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    Ok(out.trim().to_owned())
}

/// Uncommitted changes, tracked and untracked, without Orchestra's own `.orchestra/`
/// runtime folder (Go: `changedPaths`).
///
/// # Errors
///
/// Git's failure.
pub(crate) fn changed_paths(git: &GitFn<'_>) -> Result<Vec<String>, GitRunError> {
    let args = [
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--ignore-submodules=all",
    ];
    let mut paths = parse_porcelain_z(&git(GIT_TIMEOUT, &args)?);
    paths.retain(|p| p != ".orchestra" && !p.starts_with(".orchestra/"));
    Ok(paths)
}

/// How many commits `branch` has that `target` does not, both branch names (Go:
/// `aheadCount`).
///
/// # Errors
///
/// Git's failure, or an answer that isn't a number.
pub(crate) fn ahead_count(git: &GitFn<'_>, target: &str, branch: &str) -> Result<u32, GitRunError> {
    let range = format!("refs/heads/{target}..refs/heads/{branch}");
    let args = ["rev-list", "--count", "--end-of-options", &range];
    let out = git(GIT_TIMEOUT, &args)?;
    out.trim()
        .parse()
        .map_err(|err| GitRunError::Failed(format!("parsing {:?}: {err}", out.trim())))
}

/// Go's `samePath`: whether two paths name the same existing file or folder.
fn same_path(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && find::same_existing_file(Path::new(a), Path::new(b))
}

/// Go's `gitdirOf`: a `gitdir: <path>` file (or a bare path) read as a cleaned
/// absolute path, or empty.
fn gitdir_of(file: &str) -> String {
    let Ok(bytes) = fs::read(file) else {
        return String::new();
    };
    if bytes.len() as u64 > MAX_LINK_FILE {
        return String::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let text = text.trim();
    let p = text.strip_prefix("gitdir:").unwrap_or(text).trim();
    if p.is_empty() {
        return String::new();
    }
    let p = if gopath::is_abs(Style::NATIVE, p) {
        p.to_owned()
    } else {
        gopath::join(Style::NATIVE, &gopath::dir(Style::NATIVE, file), p)
    };
    gopath::clean(Style::NATIVE, &p)
}

#[cfg(test)]
#[path = "worktree_tests.rs"]
pub(crate) mod tests;
