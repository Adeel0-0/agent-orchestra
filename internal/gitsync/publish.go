package gitsync

import (
	"os"
	"path/filepath"
)

// Publishing one exact commit. Nothing here reads "whatever the branch is now" once the
// commit to publish is known: someone who ignores the writer lock can commit at any moment.

// Head is the commit at HEAD, "" before the first commit or if git fails.
func (e *Engine) Head() string { return e.output("rev-parse", "--verify", "-q", "HEAD") }

// CommitOf is the commit that name stands for now, "" if there is none.
func (e *Engine) CommitOf(name string) string {
	return e.output("rev-parse", "--verify", "-q", name+"^{commit}")
}

// TreeOf is commit's tree, "" if git fails.
func (e *Engine) TreeOf(commit string) string {
	return e.output("rev-parse", "--verify", "-q", commit+"^{tree}")
}

// IsOnTopOf reports whether commit's only parent is parent ("": it has none).
func (e *Engine) IsOnTopOf(commit, parent string) bool {
	want := commit
	if parent != "" {
		want += " " + parent
	}
	return commit != "" && e.output("rev-list", "--parents", "-n", "1", commit) == want
}

// RebaseCommit puts commit, the tip of branch (which is checked out), on top of upstream
// and returns the resulting commit: commit itself when upstream has nothing new. The rebase
// runs in a private worktree, so nobody else's work can get into it. branch and the files
// follow only if branch is still at commit. On failure they stay as they were, and
// LastError says why.
func (e *Engine) RebaseCommit(commit, branch, upstream string) (string, bool) {
	if !e.plainNames([2]string{"upstream", upstream}, [2]string{"branch", branch}) {
		return "", false
	}
	// As `git rebase` does: work that isn't committed must not be left out silently.
	e.refresh()
	if !e.run("diff-index", "--quiet", "--ignore-submodules", "HEAD", "--").Success {
		return "", e.fail("cannot rebase: there are uncommitted changes")
	}
	onto := e.CommitOf(upstream)
	if onto == "" {
		return "", e.fail("invalid upstream '" + upstream + "'")
	}
	if e.run("merge-base", "--is-ancestor", onto, commit).Success {
		return commit, true
	}
	rebased, ok := e.rebaseAside(commit, onto)
	if !ok || !e.moveBranch(branch, commit, rebased) {
		return "", false
	}
	return rebased, true
}

// rebaseAside rebases commit onto onto in a temporary worktree and returns the result.
func (e *Engine) rebaseAside(commit, onto string) (string, bool) {
	tmp, err := os.MkdirTemp("", "orchestra-rebase-")
	if err != nil {
		return "", e.fail(err.Error())
	}
	tree := filepath.Join(tmp, "tree")
	defer func() {
		removed := e.run("worktree", "remove", "--force", tree).Success
		os.RemoveAll(tmp)
		if !removed {
			// Its folder is gone now, so git only has to forget it. Never `worktree prune`:
			// that also forgets worktrees whose folder is away for a while.
			e.run("worktree", "remove", "--force", tree)
		}
	}()
	// Without hooks: a post-checkout hook expects the project's folder, with its tools.
	noHooks := "core.hooksPath=" + filepath.Join(tmp, "no-hooks")
	if !e.git("-c", noHooks, "worktree", "add", "-q", "--detach", tree, commit) {
		return "", false
	}
	// updateRefs would also move other branches that point at these commits.
	if !e.git("-C", tree, "-c", "rebase.updateRefs=false", "rebase", onto) {
		return "", false
	}
	rebased := e.output("-C", tree, "rev-parse", "--verify", "-q", "HEAD")
	if rebased == "" {
		return "", e.fail("could not read the rebased commit")
	}
	return rebased, true
}

// refresh makes the index notice files that were only touched, not changed.
func (e *Engine) refresh() { e.run("update-index", "-q", "--refresh") }

// moveBranch moves the checked-out branch, the index and the files from one commit to
// another. Files with changes that are in the way, or a branch that is no longer at from,
// stop it with nothing lost.
func (e *Engine) moveBranch(branch, from, to string) bool {
	ref := "refs/heads/" + branch
	if e.output("symbolic-ref", "-q", "HEAD") != ref || e.Head() != from {
		return e.fail("HEAD moved during the rebase")
	}
	e.refresh()
	if !e.git("read-tree", "-m", "-u", from, to) {
		return false
	}
	if e.git("update-ref", "-m", "orchestra: rebase", ref, to, from) {
		return true
	}
	// The branch stays, so the files go back, unless someone's commit already took them in.
	reason := e.LastError
	if staged := e.StagedTree(); staged == "" || staged != e.TreeOf("HEAD") {
		if !e.git("read-tree", "-m", "-u", to, from) {
			reason += "; the files were left with the remote's changes: " + e.LastError
		}
	}
	e.LastError = reason
	return false
}
