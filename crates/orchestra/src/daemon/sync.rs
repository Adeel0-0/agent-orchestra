//! The git half of the pipeline (Go: `executeGitSync` in `internal/daemon/daemon.go`): it
//! commits exactly the work that was handed off and publishes exactly that commit.

use super::{Daemon, handoff, text_member};
use crate::core::config::GitSync;
use crate::core::model::{EventType, Map};
use crate::gitsync::route::RouteError;
use crate::gitsync::{self, Route, Snapshot};
use crate::gojson::Value;

/// Why a sync stops when the work tree is no longer the one handed off.
const TREE_CHANGED: &str = "the work tree changed after the handoff";

impl Daemon {
    fn sync_failed(&self, step: &str, err: &str) -> bool {
        self.emit(
            EventType::GitSyncFailed,
            Map::from([
                text_member("step", step),
                text_member("error", &gitsync::hide_credentials(err)),
            ]),
        );
        false
    }

    /// Stops at the first failing step and emits `GIT_SYNC_FAILED` naming it (Go:
    /// `executeGitSync`).
    pub(super) fn execute_git_sync(&mut self, want: Option<&Snapshot>) -> bool {
        let cfg = self.config.git.clone();
        // The pushing steps would refuse a misread name, but only after the commit;
        // check them all before anything is staged.
        if cfg.auto_push {
            let mut names = vec![("remote", &cfg.remote), ("branch", &cfg.main_branch)];
            names.extend(cfg.sync_branches.iter().map(|b| ("branch", b)));
            for (kind, value) in names {
                let msg = gitsync::name_error(kind, value);
                if !msg.is_empty() {
                    return self.sync_failed("config", &msg);
                }
            }
        }
        let st = self.git.status();
        if st.branch != cfg.main_branch {
            let msg = format!(
                "checked out '{}', expected '{}'",
                st.branch, cfg.main_branch
            );
            return self.sync_failed("branch", &msg);
        }
        if cfg.auto_push && self.route_changed() {
            return false;
        }

        // Verification ran without the agents' lock, and must not change what would be
        // committed: the tree must still be the one handed off.
        if let Some(want) = want {
            let Some(got) = self.git.snapshot() else {
                let msg = format!("could not read the work tree: {}", self.git.last_error);
                return self.sync_failed("tree", &msg);
            };
            if got != *want {
                return self.sync_failed("tree", &self.tree_changed(TREE_CHANGED, &got, want));
            }
        }

        // The one commit to publish: the handed-off HEAD, or the daemon's commit on top of
        // it.
        let mut work = want.map_or_else(|| self.git.head(), |want| want.head.clone());
        if !st.is_clean && cfg.auto_commit {
            match self.commit_handoff(&cfg.commit_prefix, want) {
                Some(None) => {}
                Some(Some(commit)) => work = commit,
                None => return false,
            }
        }

        // Everything below publishes the commit, so it only runs when pushing.
        if cfg.auto_push && !self.publish(&cfg, &work) {
            return false;
        }

        let synced = if cfg.auto_push {
            cfg.sync_branches
                .iter()
                .map(|b| Value::String(b.clone()))
                .collect()
        } else {
            Vec::new()
        };
        self.emit(
            EventType::GitSynced,
            Map::from([
                text_member("main_branch", &cfg.main_branch),
                ("synced_branches".to_owned(), Value::Array(synced)),
                ("pushed".to_owned(), Value::Bool(cfg.auto_push)),
            ]),
        );
        true
    }

    /// Brings the remote's main branch and the sync branches up to `work`, rebased onto the
    /// remote's commits (Go: the pushing half of `executeGitSync`). `false` once a failure
    /// was emitted.
    fn publish(&mut self, cfg: &GitSync, work: &str) -> bool {
        if !self.git.fetch(&cfg.remote) {
            return self.sync_failed("fetch", &self.git.last_error);
        }
        let upstream = format!("{}/{}", cfg.remote, cfg.main_branch);
        let Some(work) = self.git.rebase_commit(work, &cfg.main_branch, &upstream) else {
            return self.sync_failed("rebase", &self.git.last_error);
        };
        // The steps above took time: look again before anything leaves this computer.
        if self.route_changed() {
            return false;
        }
        // By its id, not as the branch, which someone else may have moved.
        if !self
            .git
            .fast_forward_branch(&cfg.main_branch, &work, &cfg.remote)
        {
            return self.sync_failed("push", &self.git.last_error);
        }
        for branch in &cfg.sync_branches {
            if self.route_changed() {
                return false;
            }
            if !self.git.fast_forward_branch(branch, &work, &cfg.remote) {
                return self.sync_failed(&format!("sync:{branch}"), &self.git.last_error);
            }
        }
        true
    }

    /// Whether the way to the remote changed since the daemon started, which is then emitted
    /// as a failure of step `remote`.
    fn route_changed(&self) -> bool {
        let change = self.route_change();
        !change.is_empty() && !self.sync_failed("remote", &change)
    }

    /// How the way to the remote differs from when the daemon started, "" if it does not (Go:
    /// `routeChange`). Any agent can change it, even from an isolated session, because
    /// worktrees share the project's Git settings; restarting the daemon accepts the change.
    fn route_change(&self) -> String {
        let Some(before) = &self.route else {
            return String::new();
        };
        let name = &self.config.git.remote;
        let now = match self.git.route(name) {
            Ok(now) => now,
            // There still is no remote, and fetching will say so.
            Err(RouteError::NoRemote(_)) if before.push.is_empty() => return String::new(),
            Err(RouteError::NoRemote(_)) => Route::default(),
            Err(err) => return format!("could not read where remote '{name}' points: {err}"),
        };
        let change = now.changes(before);
        if change.is_empty() {
            return change;
        }
        format!(
            "since the daemon started, remote '{name}' has changed: it now {change}; check it, \
             then restart the daemon to accept it"
        )
    }

    /// Stages everything and commits it if it is exactly the work handed off (Go: the
    /// commit step of `executeGitSync`). Returns the daemon's commit, `Some(None)` when there
    /// was nothing to commit, and `None` once a failure was emitted.
    fn commit_handoff(&mut self, prefix: &str, want: Option<&Snapshot>) -> Option<Option<String>> {
        let msg = format!(
            "{prefix} automated multi-agent handoff sync\n\nVerified by Agent Orchestra pipeline."
        );
        if !self.git.stage_all() {
            self.sync_failed("stage", &self.git.last_error);
            return None;
        }
        if let Some(want) = want {
            let staged = self.git.staged_tree();
            if staged != want.tree {
                let got = Snapshot {
                    head: want.head.clone(),
                    tree: staged,
                };
                self.sync_failed("tree", &self.tree_changed(TREE_CHANGED, &got, want));
                return None;
            }
            // Someone else's commit of the same files is not this handoff's: with it,
            // "nothing to commit" would leave the work out of the push.
            if self.git.head() != want.head {
                self.sync_failed(
                    "tree",
                    "HEAD moved after the handoff; nothing was published",
                );
                return None;
            }
            if staged == self.git.tree_of(&want.head) {
                return Some(None); // only the runtime folder changed: nothing to commit
            }
        }
        if !self.git.commit(&msg) {
            self.sync_failed("commit", &self.git.last_error);
            return None;
        }
        let commit = self.git.head();
        if let Some(want) = want
            && !self.is_handed_off(&commit, want)
        {
            return None;
        }
        self.emit(
            EventType::GitCommitted,
            Map::from([text_member("commit_message", &msg)]),
        );
        Some(Some(commit))
    }

    /// Whether the daemon's `commit` holds exactly the handed-off tree on the handed-off
    /// HEAD. If not, a failure is emitted.
    fn is_handed_off(&mut self, commit: &str, want: &Snapshot) -> bool {
        // A commit hook may stage more: the commit must hold exactly the handed-off tree.
        let got = Snapshot {
            head: want.head.clone(),
            tree: self.git.tree_of(commit),
        };
        if got.tree != want.tree {
            let mut reason =
                self.tree_changed("the commit changed what was handed off", &got, want);
            if !self.git.undo_commit(commit, &want.head) {
                reason += "; undoing the commit failed: ";
                reason += &self.git.last_error;
            }
            return self.sync_failed("tree", &reason);
        }
        // The same files on another parent: someone else committed at the same time.
        if !self.git.is_on_top_of(commit, &want.head) {
            let msg = "HEAD moved while the daemon committed; nothing was published";
            return self.sync_failed("tree", msg);
        }
        true
    }

    pub(super) fn tree_changed(&self, what: &str, got: &Snapshot, want: &Snapshot) -> String {
        handoff::tree_changed(&self.git, what, got, want)
    }
}
