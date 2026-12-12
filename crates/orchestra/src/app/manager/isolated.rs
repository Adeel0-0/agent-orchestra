//! Isolated sessions and every session's diff (Go: `CreateIsolatedSession` and
//! `SessionDiff` in `internal/app/review.go`).

use crate::app::errors::ApiError;
use crate::app::gitread::git_read;
use crate::app::gitrun::GIT_OUTPUT_LIMIT;
use crate::app::worktree::{SessionRepo, create_worktree, remove_worktree, worktree_root};
use crate::store::{NewSession, Session};

use super::{Manager, closed_status, with_store};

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
        let session = with_store(&self.store, |s| s.session(sid))?;
        let Some(base) = session.base_commit.clone().filter(|b| !b.is_empty()) else {
            return Ok(out);
        };
        out.base = base;
        if closed_status(&session.status) {
            return Ok(out);
        }
        let cwd = self.folder_of(&session)?;
        let mut pin: Vec<String> = Vec::new();
        if session.worktree.as_deref().is_some_and(|w| !w.is_empty()) {
            let pid = session.project_id.clone();
            let project = with_store(&self.store, |s| s.project(&pid))?;
            pin.extend(SessionRepo::open(&project.path, &cwd)?.args());
        }
        let with_pin = |args: &[&str]| -> Vec<String> {
            pin.iter()
                .cloned()
                .chain(args.iter().map(|a| (*a).to_owned()))
                .collect()
        };
        let diff_args = with_pin(&["diff", "--no-ext-diff", "--no-textconv", &out.base, "--"]);
        let diff = git_read(&cwd, GIT_OUTPUT_LIMIT, &as_strs(&diff_args))?;
        let list_args = with_pin(&["ls-files", "--others", "--exclude-standard", "-z"]);
        let untracked = git_read(&cwd, GIT_OUTPUT_LIMIT, &as_strs(&list_args))?;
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
}

fn as_strs(args: &[String]) -> Vec<&str> {
    args.iter().map(String::as_str).collect()
}

#[cfg(test)]
#[path = "isolated_tests.rs"]
pub(super) mod tests;
