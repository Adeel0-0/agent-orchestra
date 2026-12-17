//! Isolated sessions and every session's diff (Go: `CreateIsolatedSession` and
//! `SessionDiff` in `internal/app/review.go`).

use std::io;
use std::path::Path;

use crate::app::errors::ApiError;
use crate::app::gitread::git_read;
use crate::app::gitrun::GIT_OUTPUT_LIMIT;
use crate::app::worktree::{SessionRepo, create_worktree, remove_worktree, worktree_root};
use crate::store::{NewSession, Session};
use crate::watcher::fnmatch::go_lower;

use super::runs::agent_config_pathspecs;
use super::{Manager, closed_status, with_store};

/// Caps the files [`Manager::guard_paths`] reads inside folders Git lists whole (Go:
/// `guardWalkLimit`).
const GUARD_WALK_LIMIT: usize = 200_000;

/// What a session's changes are measured in (Go: `diffTarget`): its base commit, its
/// folder, and the Git arguments that pin a worktree to its repository.
#[derive(Default)]
struct DiffTarget {
    base: String,
    cwd: String,
    pin: Vec<String>,
    /// A closed session's folder is not read.
    closed: bool,
}

impl DiffTarget {
    fn args(&self, args: &[&str]) -> Vec<String> {
        self.pin
            .iter()
            .cloned()
            .chain(args.iter().map(|a| (*a).to_owned()))
            .collect()
    }
}

/// A session's changes against its starting commit (Go: `SessionDiffResult`).
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct SessionDiff {
    /// Empty when the folder had no git base.
    pub(crate) base: String,
    pub(crate) diff: String,
    pub(crate) untracked: Vec<String>,
    pub(crate) truncated: bool,
}

impl Manager {
    /// Go's `CreateIsolatedSession`: a session that works in its own git worktree on a
    /// new branch, starting from `base` (the project's HEAD).
    ///
    /// # Errors
    ///
    /// An unknown project; a 400 for an empty base; the worktree's and the store's
    /// errors.
    pub(crate) fn create_isolated_session(
        &self,
        pid: &str,
        new: &NewSession<'_>,
        base: &str,
    ) -> Result<Session, ApiError> {
        let (project, root) = with_store(&self.store, |s| {
            let project = s.project(pid)?;
            Ok((project, s.root().to_string_lossy().into_owned()))
        })?;
        if base.is_empty() {
            return Err(ApiError::Request(
                "Isolated sessions need a git project with at least one commit".to_owned(),
            ));
        }
        let log = |line: &str| self.log(line);
        let (path, branch) = create_worktree(&project.path, &root, pid, base, &log)?;
        let created = with_store(&self.store, |s| {
            s.create_session_in(pid, new, Some(base), Some(&path))
        });
        match created {
            Ok(session) => Ok(session),
            Err(err) => {
                let wt_root = worktree_root(&root);
                if let Err(rm) =
                    remove_worktree(&project.path, &wt_root, &path, &branch, true, false)
                {
                    self.log(&format!(
                        "orchestra app: removing unused worktree {path}: {rm}"
                    ));
                }
                Err(err)
            }
        }
    }

    /// Go's `SessionDiff`: the session's uncommitted and committed changes against its
    /// base commit. An isolated session's repository is pinned (see [`SessionRepo`]);
    /// a closed session's worktree is gone, so its diff is empty.
    ///
    /// # Errors
    ///
    /// An unknown session; a forged worktree link (409); git's failures; a 400 when
    /// git can't diff against the saved base.
    pub(crate) fn session_diff(&self, sid: &str) -> Result<SessionDiff, ApiError> {
        let mut out = SessionDiff::default();
        let t = self.diff_target(sid)?;
        if t.base.is_empty() {
            return Ok(out);
        }
        out.base.clone_from(&t.base);
        if t.closed {
            return Ok(out);
        }
        let cwd = &t.cwd;
        let diff_args = t.args(&["diff", "--no-ext-diff", "--no-textconv", &out.base, "--"]);
        let diff = git_read(cwd, GIT_OUTPUT_LIMIT, &as_strs(&diff_args))?;
        let list_args = t.args(&["ls-files", "--others", "--exclude-standard", "-z"]);
        let untracked = git_read(cwd, GIT_OUTPUT_LIMIT, &as_strs(&list_args))?;
        let Some(diff) = diff else {
            return Err(ApiError::Request(
                "Git diff is unavailable; the saved base may no longer exist".to_owned(),
            ));
        };
        out.diff = diff.text;
        out.truncated = diff.truncated || untracked.as_ref().is_some_and(|u| u.truncated);
        if let Some(list) = untracked {
            out.untracked = list
                .text
                .split('\0')
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect();
        }
        Ok(out)
    }

    /// Go's `diffTarget`.
    fn diff_target(&self, sid: &str) -> Result<DiffTarget, ApiError> {
        let mut t = DiffTarget::default();
        let session = with_store(&self.store, |s| s.session(sid))?;
        let Some(base) = session.base_commit.clone().filter(|b| !b.is_empty()) else {
            return Ok(t);
        };
        t.base = base;
        t.closed = closed_status(&session.status);
        if t.closed {
            return Ok(t);
        }
        t.cwd = self.folder_of(&session)?;
        if session.worktree.as_deref().is_some_and(|w| !w.is_empty()) {
            let pid = session.project_id.clone();
            let project = with_store(&self.store, |s| s.project(&pid))?;
            t.pin
                .extend(SessionRepo::open(&project.path, &t.cwd)?.args());
        }
        Ok(t)
    }

    /// Go's `guardPaths`: every path that changed in a session's folder since its base,
    /// for the agent-settings guard. Tracked changes (staged, unstaged or committed;
    /// both names of a rename), untracked files and ignored files, NUL-separated so none
    /// is quoted. Git lists a wholly ignored folder, a nested repository and a staged
    /// one as the folder alone; those folders are read file by file (links are not
    /// followed, nested `.git` folders are skipped). The diff doesn't look inside nested
    /// repositories, so their configuration runs nothing. A tracked settings file Git
    /// was told not to check (assume-unchanged or skip-worktree) is listed too, since
    /// its edits would not show.
    ///
    /// # Errors
    ///
    /// The session lookup's errors, and a 400 when a listing fails or is cut: an
    /// incomplete list must not pass the guard.
    pub(crate) fn guard_paths(&self, sid: &str) -> Result<Vec<String>, ApiError> {
        let t = self.diff_target(sid)?;
        if t.base.is_empty() || t.closed {
            return Ok(Vec::new());
        }
        let list = |args: &[&str]| -> Result<Vec<String>, ApiError> {
            let args = t.args(args);
            let Some(out) = git_read(&t.cwd, GIT_OUTPUT_LIMIT, &as_strs(&args))? else {
                return Err(ApiError::Request(
                    "Git could not list the changed files; the saved base may no longer exist"
                        .to_owned(),
                ));
            };
            if out.truncated {
                return Err(too_many_changed_files());
            }
            Ok(out
                .text
                .split('\0')
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect())
        };
        let mut paths = Vec::new();
        for args in [
            &[
                "diff",
                "--name-only",
                "-z",
                "--no-renames",
                "--ignore-submodules=dirty",
                &t.base,
                "--",
            ][..],
            &["ls-files", "--others", "--exclude-standard", "-z"],
            &[
                "ls-files",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
                "-z",
            ],
        ] {
            paths.extend(list(args)?);
        }
        let specs = agent_config_pathspecs();
        let flag_args: Vec<&str> = ["ls-files", "-v", "-z", "--"]
            .into_iter()
            .chain(specs.iter().map(String::as_str))
            .collect();
        for entry in list(&flag_args)? {
            if let Some((tag, name)) = entry.split_once(' ')
                && (tag == "S" || go_lower(tag) == tag)
            {
                paths.push(name.to_owned());
            }
        }
        walk_guard_folders(&t.cwd, &paths)
    }
}

/// Go's `walkGuardFolders`: adds the files inside every listed path that is a folder on
/// disk, in Go's order (each folder's entries sorted by name, depth first, a folder
/// before what it holds).
fn walk_guard_folders(cwd: &str, paths: &[String]) -> Result<Vec<String>, ApiError> {
    let mut out = paths.to_vec();
    for p in paths {
        let rel = p.strip_suffix('/').unwrap_or(p);
        let root = Path::new(cwd).join(rel);
        let info = match std::fs::symlink_metadata(&root) {
            Ok(info) => info,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue, // a deleted file
            Err(_) => return Err(could_not_check(p)),
        };
        if !info.is_dir() {
            continue;
        }
        match walk_folder(&root, rel, &mut out) {
            Ok(()) => {}
            Err(Walk::Limit) => return Err(too_many_changed_files()),
            Err(Walk::Io) => return Err(could_not_check(p)),
        }
    }
    Ok(out)
}

/// Why a walk stopped; either way the guard refuses.
enum Walk {
    /// Past [`GUARD_WALK_LIMIT`].
    Limit,
    /// A folder couldn't be read.
    Io,
}

/// One listed folder of [`walk_guard_folders`], read with an explicit stack: an agent
/// can nest folders deeper than a thread's stack allows recursion (Go's stacks grow).
/// `rel` is the folder's path as Git writes it.
fn walk_folder(root: &Path, rel: &str, out: &mut Vec<String>) -> Result<(), Walk> {
    let mut stack = vec![(rel.to_owned(), sorted_entries(root)?.into_iter())];
    while let Some((dir, entries)) = stack.last_mut() {
        let Some(entry) = entries.next() else {
            stack.pop();
            continue;
        };
        // Go's DirEntry type comes from Lstat: a link is never a folder. An entry gone
        // before its type is read is left out, as Go's ReadDir does.
        let is_dir = match entry.file_type() {
            Ok(kind) => kind.is_dir(),
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return Err(Walk::Io),
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_dir && name == ".git" {
            continue;
        }
        if out.len() >= GUARD_WALK_LIMIT {
            return Err(Walk::Limit);
        }
        let child = format!("{dir}/{name}");
        out.push(child.clone());
        if is_dir {
            let inner = sorted_entries(&entry.path())?;
            stack.push((child, inner.into_iter()));
        }
    }
    Ok(())
}

/// A folder's entries sorted by name, as Go's `os.ReadDir` gives them.
fn sorted_entries(dir: &Path) -> Result<Vec<std::fs::DirEntry>, Walk> {
    let mut entries = std::fs::read_dir(dir)
        .and_then(|it| it.collect::<io::Result<Vec<_>>>())
        .map_err(|_| Walk::Io)?;
    entries.sort_by_cached_key(std::fs::DirEntry::file_name);
    Ok(entries)
}

fn too_many_changed_files() -> ApiError {
    ApiError::Request("Too many changed files to check for agent settings".to_owned())
}

fn could_not_check(p: &str) -> ApiError {
    ApiError::Request(format!("Could not check {p} for agent settings"))
}

fn as_strs(args: &[String]) -> Vec<&str> {
    args.iter().map(String::as_str).collect()
}

#[cfg(test)]
#[path = "isolated_tests.rs"]
pub(super) mod tests;
