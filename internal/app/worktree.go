package app

import (
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/gitsync"
	"github.com/Adeel0-0/agent-orchestra/internal/model"
)

const (
	gitWriteTimeout = 2 * time.Minute
	branchPrefix    = "orchestra/"
	worktreesDir    = "worktrees"
	runtimeIgnore   = "# Agent Orchestra runtime files (writer lock, events)\n*\n"
)

// Agents can write any file in their worktree, so nothing git reads from there may
// decide what git executes. Every review git command therefore:
//   - disables hooks (core.hooksPath at the null device): a Husky-style project's
//     hooks live in the worktree, where the agent can rewrite them;
//   - for worktree commands, names the repository with --git-dir/--work-tree instead
//     of following the worktree's .git file, which the agent could point at a
//     repository whose config runs filters or credential helpers (sessionRepo).
//   - never recurses into submodules, which would run git under a nested
//     repository's own (agent-written) config.
var noHooks = []string{"-c", "core.hooksPath=" + os.DevNull, "-c", "submodule.recurse=false"}

// gitError is a failed git command. Its message is the last line git printed on
// stderr, which is what the user needs to see ("CONFLICT ...", "nothing to commit").
type gitError struct {
	args   []string
	stderr string
	err    error
}

func (e *gitError) Error() string {
	msg := lastLine(e.stderr)
	if msg == "" {
		msg = fmt.Sprintf("git %s failed: %v", e.args[0], e.err)
	}
	// Older git versions echo remote URLs with credentials in them.
	return gitsync.HideCredentials(msg)
}

func lastLine(s string) string {
	lines := strings.Split(strings.TrimSpace(s), "\n")
	for i := len(lines) - 1; i >= 0; i-- {
		if l := strings.TrimSpace(lines[i]); l != "" {
			return l
		}
	}
	return ""
}

// gitFn runs one git command in a fixed repository.
type gitFn func(timeout time.Duration, args ...string) (string, error)

// projectGit runs git in the project folder, which belongs to the user.
func projectGit(project string) gitFn {
	return func(timeout time.Duration, args ...string) (string, error) { return gitRun(project, timeout, args...) }
}

// gitRun runs a git command that may change the repository. Like gitRead it disables
// fsmonitor hooks and pagers and never prompts; it also disables hooks, and keeps
// stderr so failures can be explained. Output is capped at gitOutputLimit.
func gitRun(cwd string, timeout time.Duration, args ...string) (string, error) {
	return gitRunWith(cwd, timeout, nil, nil, args...)
}

// gitRunWith is gitRun with more settings (-c name=value), which win over its own, and
// environment variables.
func gitRunWith(cwd string, timeout time.Duration, config []string, env map[string]string, args ...string) (string, error) {
	ctx, cancel := context.WithTimeout(context.Background(), timeout)
	defer cancel()
	argv := append([]string{"-c", "core.fsmonitor=false", "-c", "safe.bareRepository=explicit"}, noHooks...)
	argv = append(append(append(argv, config...), "--no-pager", "-C", cwd), args...)
	cmd := exec.CommandContext(ctx, "git", argv...)
	if err := shimGuard(cmd); err != nil {
		return "", conflictErr(err.Error())
	}
	cmd.WaitDelay = 2 * time.Second
	cmd.Env = append(os.Environ(), "GIT_TERMINAL_PROMPT=0", "GIT_EDITOR=true")
	for name, value := range env {
		cmd.Env = append(cmd.Env, name+"="+value)
	}
	stdout := &capWriter{limit: gitOutputLimit, full: func() {}}
	stderr := &capWriter{limit: 64 * 1024, full: func() {}}
	cmd.Stdout, cmd.Stderr = stdout, stderr
	err := cmd.Run()
	if errors.Is(ctx.Err(), context.DeadlineExceeded) {
		return "", conflictErr(fmt.Sprintf("git %s timed out after %s", firstSubcommand(args), timeout))
	}
	if errors.Is(err, exec.ErrNotFound) {
		return "", requestErr("git is not installed")
	}
	if err != nil {
		return "", &gitError{args: args, stderr: decodeReplace(stderr.buf), err: err}
	}
	return decodeReplace(stdout.buf), nil
}

func firstSubcommand(args []string) string {
	for _, a := range args {
		if !strings.HasPrefix(a, "-") {
			return a
		}
	}
	return "command"
}

// worktreeRoot is where isolated sessions live: inside Orchestra's data folder, never
// inside the project, so agents in different sessions cannot see each other's files.
func worktreeRoot(dataRoot string) string { return filepath.Join(dataRoot, worktreesDir) }

// createWorktree checks out base on a new orchestra/<id> branch in a fresh folder under
// the data folder, and makes its .orchestra runtime folder ignore itself.
func createWorktree(project, dataRoot, projectID, base string) (path, branch string, err error) {
	root := worktreeRoot(dataRoot)
	if overlaps(root, project) {
		return "", "", requestErr("Orchestra's data folder overlaps the project; isolated sessions need it outside the project")
	}
	id := model.RandomHex(4)
	path = filepath.Join(root, projectID, id)
	branch = branchPrefix + id
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		return "", "", err
	}
	if _, err := gitRun(project, gitWriteTimeout, "worktree", "add", "-b", branch, "--end-of-options", path, base); err != nil {
		return "", "", requestErr("Could not create the session worktree: " + err.Error())
	}
	if _, err := openRuntimeLock(path); err != nil {
		removeWorktree(project, root, path, branch, true, false)
		return "", "", err
	}
	return path, branch, nil
}

// removeWorktree deletes a session worktree and its branch. force also deletes
// uncommitted work and an unmerged branch (discard); without it the branch must
// already be merged (after merge back). damaged allows deleting the folder directly
// when git cannot (the agent changed its .git link), and only inside Orchestra's
// worktrees folder; any other git failure is reported, never worked around.
func removeWorktree(project, root, path, branch string, force, damaged bool) error {
	var errs []string
	if _, err := os.Lstat(path); err == nil {
		args := []string{"worktree", "remove", "--end-of-options", path}
		if force {
			args = []string{"worktree", "remove", "--force", "--end-of-options", path}
		}
		if _, err := gitRun(project, gitWriteTimeout, args...); err != nil {
			if damaged && within(path, root) && !sameFolder(path, root) {
				if rmErr := os.RemoveAll(path); rmErr != nil {
					errs = append(errs, rmErr.Error())
				}
			} else {
				errs = append(errs, err.Error())
			}
		}
	}
	gitRun(project, gitWriteTimeout, "worktree", "prune")
	if branch != "" {
		flag := "-d"
		if force {
			flag = "-D"
		}
		if _, err := gitRun(project, gitWriteTimeout, "branch", flag, "--end-of-options", branch); err != nil {
			errs = append(errs, err.Error())
		}
	}
	if len(errs) > 0 {
		return errors.New(strings.Join(errs, "; "))
	}
	return nil
}

func sameFolder(a, b string) bool {
	return normcase(filepath.Clean(a)) == normcase(filepath.Clean(b))
}

// sessionRepo is an isolated session's worktree, addressed without trusting anything
// inside it: the repository is the project's, the worktree's admin folder is derived
// from the stored path, and the branch is the one Orchestra created.
type sessionRepo struct {
	project  string
	worktree string
	admin    string // <project common git dir>/worktrees/<id>
	branch   string // orchestra/<id>
}

var errForgedLink = conflictErr("The session worktree's .git link was changed, so Orchestra will not run git there. Discard the session.")

func openSessionRepo(project, worktree string) (*sessionRepo, error) {
	common, err := gitRun(project, gitTimeout, "rev-parse", "--path-format=absolute", "--git-common-dir")
	if err != nil {
		return nil, err
	}
	id := filepath.Base(worktree)
	r := &sessionRepo{project: project, worktree: worktree, branch: branchPrefix + id,
		admin: filepath.Join(strings.TrimSpace(common), "worktrees", id)}
	// The worktree's .git must be the plain file git wrote, pointing at our admin
	// folder, and the admin folder must point back at this worktree.
	link := filepath.Join(worktree, ".git")
	if info, err := os.Lstat(link); err != nil || !info.Mode().IsRegular() || info.Size() > 4096 {
		return nil, errForgedLink
	}
	if !samePath(gitdirOf(link), r.admin) || !samePath(gitdirOf(filepath.Join(r.admin, "gitdir")), link) {
		return nil, errForgedLink
	}
	return r, nil
}

// samePath reports whether two paths name the same existing file or folder. It
// compares the files themselves, not the spelling, so Windows short (8.3) and long
// names, letter case and separators do not matter.
func samePath(a, b string) bool {
	if a == "" || b == "" {
		return false
	}
	ia, errA := os.Stat(a)
	ib, errB := os.Stat(b)
	return errA == nil && errB == nil && os.SameFile(ia, ib)
}

// gitdirOf reads a "gitdir: <path>" file (or a bare path) as a cleaned absolute path.
func gitdirOf(file string) string {
	b, err := os.ReadFile(file)
	if err != nil || len(b) > 4096 {
		return ""
	}
	p := strings.TrimSpace(strings.TrimPrefix(strings.TrimSpace(string(b)), "gitdir:"))
	if p == "" {
		return ""
	}
	if !filepath.IsAbs(p) {
		p = filepath.Join(filepath.Dir(file), p)
	}
	return filepath.Clean(p)
}

// args are the global options that pin git to this worktree's repository.
func (r *sessionRepo) args() []string {
	return []string{"--git-dir=" + r.admin, "--work-tree=" + r.worktree}
}

func (r *sessionRepo) git(timeout time.Duration, args ...string) (string, error) {
	return gitRun(r.worktree, timeout, append(r.args(), args...)...)
}

// onBranch refuses a worktree the agent switched to another branch.
func (r *sessionRepo) onBranch() error {
	head, err := r.git(gitTimeout, "symbolic-ref", "-q", "HEAD")
	if err != nil || strings.TrimSpace(head) != "refs/heads/"+r.branch {
		return conflictErr("The session worktree is no longer on its branch " + r.branch + "; switch it back or discard the session")
	}
	return nil
}

// currentBranch is the checked-out branch name, or "HEAD" when detached.
func currentBranch(git gitFn) (string, error) {
	out, err := git(gitTimeout, "rev-parse", "--abbrev-ref", "HEAD")
	return strings.TrimSpace(out), err
}

// changedPaths lists uncommitted changes (tracked and untracked), ignoring Orchestra's
// own .orchestra/ runtime folder.
func changedPaths(git gitFn) ([]string, error) {
	out, err := git(gitTimeout, "status", "--porcelain=v1", "-z", "--untracked-files=all", "--ignore-submodules=all")
	if err != nil {
		return nil, err
	}
	var paths []string
	for _, p := range gitsync.ParsePorcelainZ(out) {
		if p != ".orchestra" && !strings.HasPrefix(p, ".orchestra/") {
			paths = append(paths, p)
		}
	}
	return paths, nil
}

// aheadCount is how many commits branch has that target does not (both branch names).
func aheadCount(git gitFn, target, branch string) (int, error) {
	out, err := git(gitTimeout, "rev-list", "--count", "--end-of-options", "refs/heads/"+target+"..refs/heads/"+branch)
	if err != nil {
		return 0, err
	}
	return strconv.Atoi(strings.TrimSpace(out))
}
