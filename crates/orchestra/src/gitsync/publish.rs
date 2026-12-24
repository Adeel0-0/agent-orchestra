//! Publishing one exact commit (Go: `internal/gitsync/publish.go`). Nothing here reads
//! "whatever the branch is now" once the commit to publish is known: someone who ignores the
//! writer lock can commit at any moment.

use super::Engine;
use super::snapshot::Scratch;

impl Engine {
    /// The commit at HEAD, "" before the first commit or if git fails (Go: `Head`).
    #[must_use]
    pub fn head(&self) -> String {
        self.output(&["rev-parse", "--verify", "-q", "HEAD"])
    }

    /// The commit that `name` stands for now, "" if there is none (Go: `CommitOf`).
    #[must_use]
    pub fn commit_of(&self, name: &str) -> String {
        self.output(&["rev-parse", "--verify", "-q", &format!("{name}^{{commit}}")])
    }

    /// `commit`'s tree, "" if git fails (Go: `TreeOf`).
    #[must_use]
    pub fn tree_of(&self, commit: &str) -> String {
        self.output(&["rev-parse", "--verify", "-q", &format!("{commit}^{{tree}}")])
    }

    /// Whether `commit`'s only parent is `parent` ("": it has none) (Go: `IsOnTopOf`).
    #[must_use]
    pub fn is_on_top_of(&self, commit: &str, parent: &str) -> bool {
        let want = if parent.is_empty() {
            commit.to_owned()
        } else {
            format!("{commit} {parent}")
        };
        !commit.is_empty() && self.output(&["rev-list", "--parents", "-n", "1", commit]) == want
    }

    /// Puts `commit`, the tip of `branch` (which is checked out), on top of `upstream` and
    /// returns the resulting commit: `commit` itself when `upstream` has nothing new (Go:
    /// `RebaseCommit`). The rebase runs in a private worktree, so nobody else's work can get
    /// into it. `branch` and the files follow only if `branch` is still at `commit`. On
    /// failure they stay as they were, and [`Engine::last_error`] says why.
    pub fn rebase_commit(&mut self, commit: &str, branch: &str, upstream: &str) -> Option<String> {
        if !self.plain_names(&[("upstream", upstream), ("branch", branch)]) {
            return None;
        }
        // As `git rebase` does: work that isn't committed must not be left out silently.
        self.refresh();
        let clean = ["diff-index", "--quiet", "--ignore-submodules", "HEAD", "--"];
        if !self.run(&clean).success {
            self.fail("cannot rebase: there are uncommitted changes".to_owned());
            return None;
        }
        let onto = self.commit_of(upstream);
        if onto.is_empty() {
            self.fail(format!("invalid upstream '{upstream}'"));
            return None;
        }
        if self
            .run(&["merge-base", "--is-ancestor", &onto, commit])
            .success
        {
            return Some(commit.to_owned());
        }
        let rebased = self.rebase_aside(commit, &onto)?;
        self.move_branch(branch, commit, &rebased)
            .then_some(rebased)
    }

    /// Rebases `commit` onto `onto` in a temporary worktree and returns the result (Go:
    /// `rebaseAside`).
    fn rebase_aside(&mut self, commit: &str, onto: &str) -> Option<String> {
        let tmp = match Scratch::new("orchestra-rebase-") {
            Ok(tmp) => tmp,
            Err(err) => {
                self.fail(err.to_string());
                return None;
            }
        };
        let tree = tmp.file("tree");
        // Without hooks: a post-checkout hook expects the project's folder, with its tools.
        let no_hooks = format!("core.hooksPath={}", tmp.file("no-hooks"));
        let rebased = self.rebase_in(&tree, &no_hooks, commit, onto);
        let remove = ["worktree", "remove", "--force", tree.as_str()];
        let removed = self.run(&remove).success;
        drop(tmp);
        if !removed {
            // Its folder is gone now, so git only has to forget it. Never `worktree prune`:
            // that also forgets worktrees whose folder is away for a while.
            self.run(&remove);
        }
        rebased
    }

    fn rebase_in(
        &mut self,
        tree: &str,
        no_hooks: &str,
        commit: &str,
        onto: &str,
    ) -> Option<String> {
        let add = [
            "-c", no_hooks, "worktree", "add", "-q", "--detach", tree, commit,
        ];
        // updateRefs would also move other branches that point at these commits.
        let rebase = ["-C", tree, "-c", "rebase.updateRefs=false", "rebase", onto];
        if !self.git(&add) || !self.git(&rebase) {
            return None;
        }
        let rebased = self.output(&["-C", tree, "rev-parse", "--verify", "-q", "HEAD"]);
        if rebased.is_empty() {
            self.fail("could not read the rebased commit".to_owned());
            return None;
        }
        Some(rebased)
    }

    /// Makes the index notice files that were only touched, not changed (Go: `refresh`).
    fn refresh(&self) {
        self.run(&["update-index", "-q", "--refresh"]);
    }

    /// Moves the checked-out branch, the index and the files from one commit to another (Go:
    /// `moveBranch`). Files with changes that are in the way, or a branch that is no longer
    /// at `from`, stop it with nothing lost.
    fn move_branch(&mut self, branch: &str, from: &str, to: &str) -> bool {
        let name = format!("refs/heads/{branch}");
        if self.output(&["symbolic-ref", "-q", "HEAD"]) != name || self.head() != from {
            return self.fail("HEAD moved during the rebase".to_owned());
        }
        self.refresh();
        if !self.git(&["read-tree", "-m", "-u", from, to]) {
            return false;
        }
        if self.git(&["update-ref", "-m", "orchestra: rebase", &name, to, from]) {
            return true;
        }
        // The branch stays, so the files go back, unless someone's commit already took them
        // in.
        let mut reason = self.last_error.clone();
        let staged = self.staged_tree();
        if (staged.is_empty() || staged != self.tree_of("HEAD"))
            && !self.git(&["read-tree", "-m", "-u", to, from])
        {
            reason.push_str("; the files were left with the remote's changes: ");
            reason.push_str(&self.last_error);
        }
        self.last_error = reason;
        false
    }
}
