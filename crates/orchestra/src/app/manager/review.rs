//! The review actions on an isolated session (Go: `ReviewState`, `Commit`, `Discard`,
//! `Merge` and `OpenPR` in `internal/app/review.go`). Verify is in `verify.rs`.
//!
//! Each action holds its folders (see `hold.rs`). Git never trusts files inside a
//! worktree: see [`SessionRepo`].

use std::fs;
use std::sync::Arc;

use orchestra_platform::find;
use orchestra_platform::gopath::{self, Style};

use super::{ApiError, Manager, closed_status, conflict, event, with_store};
use crate::app::gitrun::{GIT_TIMEOUT, GIT_WRITE_TIMEOUT, GitRunError, git_run_with, last_line};
use crate::app::turns::first_line;
use crate::app::worktree::{
    BRANCH_PREFIX, FORGED_LINK, GitFn, SessionRepo, ahead_count, changed_paths, current_branch,
    project_git, remove_worktree, worktree_root,
};
use crate::core::config::{self, Config};
use crate::gitsync::{PushGuard, Route};
use crate::gojson::Value;
use crate::players::Map;
use crate::store::{Session, py_strip};

/// Go's `reviewLease`, in seconds: covers a merge's git calls at their 2-minute timeouts.
const REVIEW_LEASE: i64 = 900;
/// Go's `maxCommitMessage`, in bytes.
const MAX_COMMIT_MESSAGE: usize = 5000;
/// Go's `maxPRText`, in bytes.
const MAX_PR_TEXT: usize = 20000;

/// Runs the GitHub CLI in a folder (Go: `prCommand`).
pub(super) type PrCommand = Arc<dyn Fn(&str, &[&str]) -> Result<String, ApiError> + Send + Sync>;

fn text(s: impl Into<String>) -> Value {
    Value::String(s.into())
}

/// An isolated session with a live worktree.
struct Isolated {
    session: Session,
    worktree: String,
    /// The project's folder.
    project: String,
}

impl Isolated {
    /// The session's repository, checked to be on its branch (Go: `repoFor`).
    fn repo(&self) -> Result<SessionRepo, ApiError> {
        let repo = SessionRepo::open(&self.project, &self.worktree)?;
        repo.on_branch()?;
        Ok(repo)
    }
}

impl Manager {
    /// Go's `isolated`.
    fn isolated(&self, sid: &str) -> Result<Isolated, ApiError> {
        let session = with_store(&self.store, |s| s.session(sid))?;
        let Some(worktree) = session.worktree.clone().filter(|w| !w.is_empty()) else {
            return Err(ApiError::Request(
                "Review actions need an isolated session".to_owned(),
            ));
        };
        if closed_status(&session.status) {
            return Err(already_closed(&session));
        }
        let project = with_store(&self.store, |s| s.project(&session.project_id))?.path;
        if fs::metadata(&worktree).is_err() {
            return Err(ApiError::Request(
                "The session's worktree folder is missing".to_owned(),
            ));
        }
        Ok(Isolated {
            session,
            worktree,
            project,
        })
    }

    /// What the review buttons can do right now (Go: `ReviewState`).
    ///
    /// # Errors
    ///
    /// An unknown session or project. A worktree that can't be used is the state's
    /// `problem`, not an error.
    pub(crate) fn review_state(&self, sid: &str) -> Result<Map, ApiError> {
        let session = with_store(&self.store, |s| s.session(sid))?;
        let project = with_store(&self.store, |s| s.project(&session.project_id))?.path;
        let cfg = load_config(&project);
        let worktree = session.worktree.clone().filter(|w| !w.is_empty());
        let verify = cfg.as_ref().and_then(|c| c.pipeline.verify_command.clone());
        let mut state = Map::from(
            [
                ("isolated", Value::Bool(worktree.is_some())),
                ("status", text(session.status.as_str())),
                ("verify_command", verify.map_or(Value::Null, Value::String)),
                ("branch", Value::Null),
                ("target_branch", Value::Null),
                ("ahead", Value::Null),
                ("dirty", Value::Null),
                ("has_remote", Value::Bool(false)),
                ("gh_available", Value::Bool(false)),
                ("problem", Value::Null),
            ]
            .map(|(k, v)| (k.to_owned(), v)),
        );
        if let Some(worktree) = worktree.filter(|_| !closed_status(&session.status)) {
            match SessionRepo::open(&project, &worktree) {
                Ok(repo) => fill_state(&mut state, &project, &repo, cfg.as_ref()),
                Err(err) => {
                    state.insert("problem".to_owned(), text(err.to_string()));
                }
            }
        }
        Ok(state)
    }

    /// Stages everything the session changed (except `.orchestra/`) and commits it on
    /// the session's branch (Go: `Commit`). Returns `commit`, the short commit id.
    ///
    /// # Errors
    ///
    /// A 400 for a bad message or a session that isn't isolated; a 409 when the folder
    /// is busy, nothing changed, a nested repository would be committed, or git failed.
    pub(crate) fn commit(self: &Arc<Self>, sid: &str, message: &Value) -> Result<Map, ApiError> {
        let msg = match message {
            Value::String(msg) if !py_strip(msg).is_empty() && msg.len() <= MAX_COMMIT_MESSAGE => {
                msg
            }
            _ => {
                return Err(ApiError::Request(
                    "message must contain 1 to 5000 characters".to_owned(),
                ));
            }
        };
        let s = self.isolated(sid)?;
        let _hold = self.hold(sid, REVIEW_LEASE, &[&s.worktree])?;
        let repo = s.repo()?;
        repo.git(
            GIT_WRITE_TIMEOUT,
            &["add", "-A", "--", ".", ":(exclude).orchestra"],
        )
        .map_err(|err| ApiError::Conflict(format!("Staging failed: {err}")))?;
        check_staged(&repo)?;
        repo.git(GIT_WRITE_TIMEOUT, &["commit", "-q", "-m", msg])
            .map_err(|err| ApiError::Conflict(format!("Commit failed: {err}")))?;
        let head = repo.git(GIT_TIMEOUT, &["rev-parse", "--short", "HEAD"])?;
        let commit = head.trim();
        let note = format!("Committed {commit}: {}", first_line(py_strip(msg)));
        self.publish_quiet(
            sid,
            &event(
                "review.committed",
                vec![("commit", text(commit)), ("message", text(note))],
            ),
        );
        Ok(Map::from([("commit".to_owned(), text(commit))]))
    }

    /// Deletes the session's worktree, its uncommitted work and its branch (Go:
    /// `Discard`). It works even when the worktree was damaged, and only ever deletes
    /// the branch Orchestra created for the session.
    ///
    /// # Errors
    ///
    /// A 400 unless `confirm` is `true`; a 409 when the folder is busy or git could
    /// not remove everything.
    pub(crate) fn discard(self: &Arc<Self>, sid: &str, confirm: &Value) -> Result<(), ApiError> {
        if *confirm != Value::Bool(true) {
            return Err(ApiError::Request(
                "Discarding deletes the session's work; repeat with confirm=true".to_owned(),
            ));
        }
        let s = self.isolated(sid)?;
        let _hold = self.hold(sid, REVIEW_LEASE, &[&s.worktree])?;
        let branch = format!(
            "{BRANCH_PREFIX}{}",
            gopath::base(Style::NATIVE, &s.worktree)
        );
        let damaged = matches!(
            SessionRepo::open(&s.project, &s.worktree),
            Err(ApiError::Conflict(reason)) if reason == FORGED_LINK
        );
        let root = self.worktrees()?;
        remove_worktree(&s.project, &root, &s.worktree, &branch, true, damaged).map_err(|err| {
            ApiError::Conflict(format!("Could not fully remove the worktree: {err}"))
        })?;
        self.close_worktree_sessions(sid, &s.worktree, "discarded")?;
        self.publish_quiet(
            sid,
            &event(
                "review.discarded",
                vec![(
                    "message",
                    text("Session discarded: worktree and branch deleted."),
                )],
            ),
        );
        Ok(())
    }

    /// Merges the session's branch into the project's current branch, then removes the
    /// worktree and branch (Go: `Merge`). A conflict aborts the merge and changes
    /// nothing. Returns `commit` and `target_branch`.
    ///
    /// # Errors
    ///
    /// A 409 when a folder is busy, either side has uncommitted changes, there is
    /// nothing to merge, or the merge stopped.
    pub(crate) fn merge(self: &Arc<Self>, sid: &str) -> Result<Map, ApiError> {
        let s = self.isolated(sid)?;
        let _hold = self.hold(sid, REVIEW_LEASE, &[&s.worktree, &s.project])?;
        let repo = s.repo()?;
        if !clean(changed_paths(&|timeout, args| repo.git(timeout, args))) {
            return Err(conflict(
                "Commit or discard the session's uncommitted changes before merging",
            ));
        }
        let pgit = project_git(&s.project);
        let Some(target) = branch_of(&pgit) else {
            return Err(conflict(
                "The project has no checked-out branch to merge into",
            ));
        };
        if !clean(changed_paths(&pgit)) {
            return Err(conflict(
                "The project folder has uncommitted changes; commit or stash them before merging",
            ));
        }
        if !ahead_count(&pgit, &target, &repo.branch).is_ok_and(|n| n > 0) {
            return Err(conflict(
                "Nothing to merge: the session branch has no new commits",
            ));
        }
        // Looked up first, so nothing can stop the cleanup once git has merged.
        let root = self.worktrees()?;
        let msg = format!("Merge {}: {}", repo.branch, s.session.title);
        let source = format!("refs/heads/{}", repo.branch);
        if let Err(err) = pgit(GIT_WRITE_TIMEOUT, &merge_args(&source, &msg)) {
            // Go ignores this result too.
            let _ = pgit(GIT_WRITE_TIMEOUT, &["merge", "--abort"]);
            return Err(ApiError::Conflict(format!(
                "Merge stopped with a conflict, nothing was changed: {err}"
            )));
        }
        // The merge is done: a failure to read its id leaves it empty, as in Go.
        let head = pgit(GIT_TIMEOUT, &["rev-parse", "--short", "HEAD"]).unwrap_or_default();
        let commit = head.trim();
        let mut note = format!("Merged {} into {target}.", repo.branch);
        if let Err(err) =
            remove_worktree(&s.project, &root, &s.worktree, &repo.branch, false, false)
        {
            note.push_str(" Cleanup left something behind: ");
            note.push_str(&err);
        }
        self.close_worktree_sessions(sid, &s.worktree, "merged")?;
        let result = [
            ("commit", text(commit)),
            ("target_branch", text(target.as_str())),
        ];
        let mut pairs = result.to_vec();
        pairs.push(("message", text(note)));
        self.publish_quiet(sid, &event("review.merged", pairs));
        Ok(Map::from(result.map(|(k, v)| (k.to_owned(), v))))
    }

    /// Pushes the session's branch and opens a pull request with the GitHub CLI (Go:
    /// `OpenPR`). Both run in the project folder, with the user's credentials. No file in
    /// the worktree decides where the branch is pushed, but a session can change the remote,
    /// which all worktrees share: a change needs the user's agreement, given in `confirm`
    /// ([`Manager::check_route`]). Returns `url`.
    ///
    /// # Errors
    ///
    /// A 400 for a bad title or body; a 409 when the folder is busy, there is no
    /// remote, changes are uncommitted, there is nothing to propose, or git or `gh`
    /// failed.
    pub(crate) fn open_pr(
        self: &Arc<Self>,
        sid: &str,
        title: &Value,
        body: &Value,
        confirm: &Value,
    ) -> Result<Map, ApiError> {
        let s = self.isolated(sid)?;
        let pr_title = optional_text(title, &s.session.title, "title")?;
        let pr_body = optional_text(body, "Opened from an Agent Orchestra session.", "body")?;
        let _hold = self.hold(sid, REVIEW_LEASE, &[&s.worktree])?;
        let repo = s.repo()?;
        let remote = remote_name(load_config(&s.project).as_ref());
        let pgit = project_git(&s.project);
        if !has_remote(&pgit, &remote) {
            return Err(ApiError::Conflict(format!(
                "The project has no '{remote}' remote to push to"
            )));
        }
        if !clean(changed_paths(&|timeout, args| repo.git(timeout, args))) {
            return Err(conflict(
                "Commit or discard the session's uncommitted changes before opening a pull request",
            ));
        }
        let Some(target) = branch_of(&pgit) else {
            return Err(conflict("The project has no checked-out branch to target"));
        };
        if !ahead_count(&pgit, &target, &repo.branch).is_ok_and(|n| n > 0) {
            return Err(conflict(
                "Nothing to propose: the session branch has no new commits",
            ));
        }
        let check = || self.check_route(&s.session.project_id, &s.project, &remote, confirm);
        let route = check()?;
        let branch = format!("refs/heads/{}", repo.branch);
        let pushed = push_along(&s.project, &remote, &branch, &route);
        // That took time, and gh reads the settings again. A push that was refused because
        // they changed is this question too.
        match (pushed, check()) {
            (_, Err(ask @ ApiError::Confirm { .. })) => return Err(ask),
            (Err(err), _) => return Err(ApiError::Conflict(format!("Push failed: {err}"))),
            (Ok(()), again) => {
                again?;
            }
        }
        let args = [
            "pr",
            "create",
            "--head",
            &repo.branch,
            "--base",
            &target,
            "--title",
            &pr_title,
            "--body",
            &pr_body,
        ];
        let out = (self.pr_command)(&s.project, &args)?;
        let url = last_line(&out);
        self.publish_quiet(
            sid,
            &event(
                "review.pr",
                vec![
                    ("url", text(url)),
                    ("message", text(format!("Opened pull request {url}"))),
                ],
            ),
        );
        Ok(Map::from([("url".to_owned(), text(url))]))
    }

    /// Where isolated sessions' worktrees live.
    fn worktrees(&self) -> Result<String, ApiError> {
        let root = with_store(&self.store, |s| Ok(s.root().to_string_lossy().into_owned()))?;
        Ok(worktree_root(&root))
    }

    /// Closes the session, and every other one on its worktree (a relay reviewer, a
    /// fallback agent), which lost it too.
    fn close_worktree_sessions(
        &self,
        sid: &str,
        worktree: &str,
        status: &str,
    ) -> Result<(), ApiError> {
        with_store(&self.store, |s| s.update_session_status(sid, status))?;
        with_store(&self.store, |s| s.close_sessions_in(worktree, status))
    }
}

/// The parts of the review state that git answers. A failed call leaves its field as it
/// was, as in Go.
fn fill_state(state: &mut Map, project: &str, repo: &SessionRepo, cfg: Option<&Config>) {
    let mut set = |key: &str, value: Value| {
        state.insert(key.to_owned(), value);
    };
    set("branch", text(repo.branch.as_str()));
    if let Err(err) = repo.on_branch() {
        set("problem", text(err.to_string()));
        return;
    }
    let pgit = project_git(project);
    if let Some(target) = branch_of(&pgit) {
        if let Ok(n) = ahead_count(&pgit, &target, &repo.branch) {
            set("ahead", Value::Number(f64::from(n)));
        }
        set("target_branch", text(target));
    }
    if let Ok(changed) = changed_paths(&|timeout, args| repo.git(timeout, args)) {
        #[expect(clippy::cast_precision_loss, reason = "Go's encoder writes an int")]
        set("dirty", Value::Number(changed.len() as f64));
    }
    set(
        "has_remote",
        Value::Bool(has_remote(&pgit, &remote_name(cfg))),
    );
    set("gh_available", Value::Bool(find::resolve("gh").is_some()));
}

/// Pushes `name` to the project's remote, and to no other address than those in `route` (Go:
/// `pushAlong`). None of the project's hooks run.
fn push_along(project: &str, remote: &str, name: &str, route: &Route) -> Result<(), String> {
    let dir = project_git(project)(
        GIT_TIMEOUT,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .map_err(|err| err.to_string())?;
    let guard = PushGuard::new(dir.trim(), "", route)?;
    let refspec = format!("{name}:{name}");
    let push = guard.push();
    let mut args: Vec<&str> = push.iter().map(String::as_str).collect();
    args.extend(["--end-of-options", remote, &refspec]);
    git_run_with(
        project,
        GIT_WRITE_TIMEOUT,
        &guard.config(),
        guard.env(),
        &args,
    )
    .map(drop)
    .map_err(|err| err.to_string())
}

/// Refuses an empty commit, and one that would record a repository the agent created
/// inside its worktree: that would be committed as a submodule, and later git commands
/// could run under that repository's config.
fn check_staged(repo: &SessionRepo) -> Result<(), ApiError> {
    let staged = repo.git(GIT_TIMEOUT, &["diff", "--cached", "--name-only", "-z"])?;
    if staged.trim_matches('\0').is_empty() {
        return Err(conflict("Nothing to commit: the session has no changes"));
    }
    let raw = repo.git(GIT_TIMEOUT, &["diff", "--cached", "--raw", "--no-abbrev"])?;
    let nested = nested_repositories(&raw);
    if nested.is_empty() {
        return Ok(());
    }
    // Go ignores this result too.
    let _ = repo.git(GIT_WRITE_TIMEOUT, &["reset", "-q"]);
    Err(ApiError::Conflict(format!(
        "The session contains a nested git repository ({}); delete its .git folder, or move it out of the session, before committing",
        nested.join(", ")
    )))
}

/// The 409 for a merged or discarded session.
pub(super) fn already_closed(session: &Session) -> ApiError {
    ApiError::Conflict(format!("This session was already {}", session.status))
}

/// The project's configuration; `None` when it can't be read, where Go goes on with
/// an empty one.
pub(super) fn load_config(project: &str) -> Option<Config> {
    config::load(project).ok()
}

/// Go's `remoteName`.
pub(super) fn remote_name(cfg: Option<&Config>) -> String {
    cfg.map(|c| c.git.remote.clone())
        .filter(|remote| !remote.is_empty())
        .unwrap_or_else(|| "origin".to_owned())
}

fn has_remote(git: &GitFn<'_>, remote: &str) -> bool {
    git(
        GIT_TIMEOUT,
        &["remote", "get-url", "--end-of-options", remote],
    )
    .is_ok()
}

/// Whether git answered that nothing is uncommitted.
fn clean(changed: Result<Vec<String>, GitRunError>) -> bool {
    changed.is_ok_and(|paths| paths.is_empty())
}

/// The project's checked-out branch; `None` when detached or unreadable.
fn branch_of(git: &GitFn<'_>) -> Option<String> {
    current_branch(git).ok().filter(|target| target != "HEAD")
}

/// The git command that brings `source` into the project's current branch (Go:
/// `mergeArgs`). `--no-ff` keeps one merge commit per session, so a session can be
/// found and reverted as a unit.
fn merge_args<'a>(source: &'a str, message: &'a str) -> [&'a str; 7] {
    [
        "merge",
        "--no-ff",
        "--no-edit",
        "-m",
        message,
        "--end-of-options",
        source,
    ]
}

/// The submodule entries in `git diff --cached --raw`, named as Go names them: by the
/// line's last word.
fn nested_repositories(raw: &str) -> Vec<&str> {
    raw.split('\n')
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let nested = fields.len() >= 6 && (fields[0] == ":160000" || fields[1] == "160000");
            fields.last().copied().filter(|_| nested)
        })
        .collect()
}

/// Go's `optionalText`: `fallback` for null, else a text that isn't blank or too long.
fn optional_text(v: &Value, fallback: &str, name: &str) -> Result<String, ApiError> {
    match v {
        Value::Null => Ok(fallback.to_owned()),
        Value::String(s) if !py_strip(s).is_empty() && s.len() <= MAX_PR_TEXT => Ok(s.clone()),
        _ => Err(ApiError::Request(format!(
            "{name} must contain 1 to 20000 characters"
        ))),
    }
}

#[cfg(test)]
#[path = "review_tests.rs"]
pub(super) mod tests;
