// Package gitsync runs the git steps of the handoff pipeline (orchestra/git_sync.py).
// Every call goes through one helper that records the last failure's stderr.
package gitsync

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"

	"github.com/Adeel0-0/agent-orchestra/internal/bus"
	"github.com/Adeel0-0/agent-orchestra/internal/runner"
)

const maxErrorChars = 2000

// Status is the working tree state reported by status and the daemon.
type Status struct {
	Branch       string
	HeadSHA      string
	IsClean      bool
	ChangedFiles []string
}

// Engine runs git in Root.
type Engine struct {
	Root      string
	LastError string // stderr (or stdout) of the most recent failed git command, last 2000 chars
	// Exclude is a folder (relative to Root, with "/") that is never staged or
	// fingerprinted: the runtime folder, which changes after every release.
	Exclude string
	runner  *runner.Runner
}

// New returns an engine for the repository at root.
func New(root string) *Engine {
	r := runner.New(root)
	return &Engine{Root: r.DefaultCwd, runner: r}
}

func (e *Engine) run(args ...string) runner.Result { return e.runEnv(nil, args...) }

func (e *Engine) runEnv(env map[string]string, args ...string) runner.Result {
	return e.runner.Run(runner.ArgsCommand(append([]string{"git"}, args...)...), runner.Options{Env: env})
}

// git runs one step and records its error output on failure.
func (e *Engine) git(args ...string) bool { return e.gitEnv(nil, args...) }

// gitEnv is git with extra environment variables.
func (e *Engine) gitEnv(env map[string]string, args ...string) bool {
	res := e.runEnv(env, args...)
	if !res.Success {
		msg := res.Stderr
		if strings.TrimSpace(msg) == "" {
			msg = res.Stdout
		}
		msg = strings.TrimSpace(msg)
		if r := []rune(msg); len(r) > maxErrorChars {
			msg = string(r[len(r)-maxErrorChars:])
		}
		e.LastError = msg
	}
	return res.Success
}

// IsGitRepo reports whether Root is inside a work tree.
func (e *Engine) IsGitRepo() bool {
	res := e.run("rev-parse", "--is-inside-work-tree")
	return res.Success && strings.TrimSpace(res.Stdout) == "true"
}

// Status reads branch, short HEAD and changed files.
func (e *Engine) Status() Status {
	st := Status{Branch: "unknown", HeadSHA: "unknown"}
	if res := e.run("rev-parse", "--abbrev-ref", "HEAD"); res.Success {
		st.Branch = strings.TrimSpace(res.Stdout)
	}
	if res := e.run("rev-parse", "--short", "HEAD"); res.Success {
		st.HeadSHA = strings.TrimSpace(res.Stdout)
	}
	res := e.run("status", "--porcelain=v1", "-z")
	st.ChangedFiles = ParsePorcelainZ(res.Stdout)
	st.IsClean = len(st.ChangedFiles) == 0
	return st
}

// ParsePorcelainZ parses `git status --porcelain=v1 -z`: entries are "XY path\0",
// and a rename or copy is followed by its original path as a separate entry.
// Unlike the Python version, the entry is never trimmed before slicing, so the
// first character of the file name is kept when X is a space (" M file").
func ParsePorcelainZ(out string) []string {
	files := []string{}
	entries := strings.Split(out, "\x00")
	for i := 0; i < len(entries); i++ {
		entry := entries[i]
		if len(entry) < 4 {
			continue
		}
		files = append(files, entry[3:])
		if x := entry[0]; x == 'R' || x == 'C' {
			i++ // skip the original path
		}
	}
	return files
}

// StageAll runs `git add .`, leaving out Exclude.
func (e *Engine) StageAll() bool {
	return e.stage(nil, e.Exclude != "" && e.run("rev-parse", "--verify", "-q", "HEAD").Success)
}

// stage runs `git add .`, then unstages the files under Exclude that HEAD doesn't have:
// the ones the daemon writes. Tracked files there are staged like any other. (An
// exclude pathspec would do it in one step, but `git add` fails when that pathspec
// names a folder .gitignore already ignores.)
// hasHead says whether HEAD exists (the caller has already asked git). The paths are
// relative to Root (--relative), as the reset reads them: Root may be a subfolder.
func (e *Engine) stage(env map[string]string, hasHead bool) bool {
	if !e.gitEnv(env, "add", ".") {
		return false
	}
	if e.Exclude == "" {
		return true
	}
	// Plain paths, whatever GIT_*_PATHSPECS the daemon inherited.
	literal := map[string]string{"GIT_LITERAL_PATHSPECS": "1", "GIT_GLOB_PATHSPECS": "", "GIT_NOGLOB_PATHSPECS": "", "GIT_ICASE_PATHSPECS": ""}
	for k, v := range env {
		literal[k] = v
	}
	list := []string{"diff", "--cached", "--name-only", "--relative", "-z", "--no-renames", "--diff-filter=A", "HEAD", "--", e.Exclude}
	if !hasHead {
		list = []string{"ls-files", "-z", "--", e.Exclude} // before the first commit, every entry is new
	}
	res := e.runEnv(literal, list...)
	if !res.Success {
		return e.fail("listing new runtime files failed: " + strings.TrimSpace(res.Stderr))
	}
	if res.Stdout == "" {
		return true
	}
	tmp, err := os.MkdirTemp("", "orchestra-paths-")
	if err != nil {
		return e.fail(err.Error())
	}
	defer os.RemoveAll(tmp)
	paths := filepath.Join(tmp, "paths")
	if err := os.WriteFile(paths, []byte(res.Stdout), 0o600); err != nil {
		return e.fail(err.Error())
	}
	return e.gitEnv(literal, "reset", "-q", "--pathspec-from-file="+paths, "--pathspec-file-nul")
}

// fail records msg as LastError and returns false.
func (e *Engine) fail(msg string) bool {
	e.LastError = msg
	return false
}

// Snapshot is what a handoff hands off: HEAD ("" before the first commit) and the tree
// that StageAll would stage and Commit would record.
type Snapshot struct {
	Head string
	Tree string
}

// Snapshot reads HEAD and the tree `git add .` would stage, staging into a copy of the
// index so the real one (and what an agent staged in it) is left as it is. ok is false
// when any step fails.
func (e *Engine) Snapshot() (snap Snapshot, ok bool) {
	if res := e.run("rev-parse", "--verify", "-q", "HEAD"); res.Success {
		snap.Head = strings.TrimSpace(res.Stdout)
	}
	res := e.run("rev-parse", "--git-path", "index")
	if !res.Success {
		return Snapshot{}, e.fail("could not find the index: " + strings.TrimSpace(res.Stderr))
	}
	index := strings.TrimSpace(res.Stdout)
	if !filepath.IsAbs(index) {
		index = filepath.Join(e.Root, index)
	}
	tmp, err := os.MkdirTemp("", "orchestra-index-")
	if err != nil {
		return Snapshot{}, e.fail(err.Error())
	}
	defer os.RemoveAll(tmp)
	copyIndex := filepath.Join(tmp, "index")
	if err := copyWithTime(index, copyIndex); err != nil && !errors.Is(err, os.ErrNotExist) {
		return Snapshot{}, e.fail(err.Error())
	}
	env := map[string]string{"GIT_INDEX_FILE": copyIndex}
	if !e.stage(env, snap.Head != "") {
		return Snapshot{}, false
	}
	tree := e.runEnv(env, "write-tree")
	if !tree.Success {
		return Snapshot{}, e.fail("write-tree failed: " + strings.TrimSpace(tree.Stderr))
	}
	snap.Tree = strings.TrimSpace(tree.Stdout)
	if snap.Tree == "" {
		return Snapshot{}, e.fail("write-tree printed no tree")
	}
	return snap, true
}

// copyWithTime copies a file for this user only and keeps its modification time: git
// compares the index's with the files' to notice an edit made right after staging. The time
// is read first, so an index replaced meanwhile looks older, which only makes git look closer.
// Windows can briefly refuse the index while another git replaces it, such as the daemon's own
// `git status`, so reading it is tried again.
func copyWithTime(from, to string) error {
	info, err := os.Stat(from)
	if err != nil {
		return err
	}
	var data []byte
	err = bus.RetrySharing(func() (err error) {
		data, err = os.ReadFile(from)
		return err
	})
	if err != nil {
		return err
	}
	if err := os.WriteFile(to, data, 0o600); err != nil {
		return err
	}
	return os.Chtimes(to, info.ModTime(), info.ModTime())
}

// StagedTree is the tree of the real index (`git write-tree`), "" if git fails.
func (e *Engine) StagedTree() string { return e.output("write-tree") }

// output is a command's trimmed output, "" if it fails.
func (e *Engine) output(args ...string) string {
	res := e.run(args...)
	if !res.Success {
		return ""
	}
	return strings.TrimSpace(res.Stdout)
}

// ChangedBetween lists the paths that differ between two trees ("" is the empty tree),
// nil if git fails.
func (e *Engine) ChangedBetween(a, b string) []string {
	const empty = "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
	if a == "" {
		a = empty
	}
	if b == "" {
		b = empty
	}
	res := e.run("diff-tree", "-r", "--name-only", "--no-renames", "-z", a, b, "--")
	if !res.Success {
		return nil
	}
	var names []string
	for _, n := range strings.Split(res.Stdout, "\x00") {
		if n != "" {
			names = append(names, n)
		}
	}
	return names
}

// UndoCommit removes commit, just made on top of head (before the first commit, head ""),
// keeping the index and files. It refuses unless commit is still the branch tip and head
// its only parent, and moves the branch only from it, so nobody else's commit is dropped.
func (e *Engine) UndoCommit(commit, head string) bool {
	if e.Head() != commit || !e.IsOnTopOf(commit, head) {
		return e.fail("HEAD moved since the commit; not undoing it")
	}
	if head == "" {
		return e.git("update-ref", "-d", "HEAD", commit)
	}
	return e.git("update-ref", "HEAD", head, commit)
}

// Commit runs `git commit -m message`.
func (e *Engine) Commit(message string) bool { return e.git("commit", "-m", message) }

// misreadPrefixes are first characters that make git read a remote or branch as
// something else: "-" an option (--upload-pack=, --receive-pack=, --exec=, -x run
// commands), "+" a force-push refspec, ":" a delete refspec.
var misreadPrefixes = []struct{ prefix, meaning string }{
	{"-", "an option"},
	{"+", "a force-push refspec"},
	{":", "a delete refspec"},
}

// NameError explains why value (a remote, branch or upstream, named by kind) cannot be
// passed to git as a plain argument, or returns "" when it can. An empty name is
// refused too: as a push source it would make "<empty>:refs/heads/x", a delete.
func NameError(kind, value string) string {
	if value == "" {
		return fmt.Sprintf("refusing %s name %q: it is empty", kind, value)
	}
	for _, p := range misreadPrefixes {
		if strings.HasPrefix(value, p.prefix) {
			return fmt.Sprintf("refusing %s name %q: it starts with %q, so git would read it as %s", kind, value, p.prefix, p.meaning)
		}
	}
	return ""
}

// plainNames reports whether every name can be passed to git as a plain argument. If
// one can't, LastError says why (NameError) and git is not run.
func (e *Engine) plainNames(names ...[2]string) bool {
	for _, n := range names {
		if msg := NameError(n[0], n[1]); msg != "" {
			e.LastError = msg
			return false
		}
	}
	return true
}

// Fetch runs `git fetch <remote> --prune`.
func (e *Engine) Fetch(remote Pin) bool {
	if !e.plainNames([2]string{"remote", remote.Remote}) {
		return false
	}
	return e.gitEnv(remote.Env, "fetch", remote.Remote, "--prune")
}

// FastForwardBranch moves remote target up to source, a commit or a local branch, with
// `git push <remote> <source>:refs/heads/<target>`. The remote refuses anything
// but a fast-forward, and nothing is checked out under the agents. With a route that was
// read from the repository, git refuses to push to any other address.
func (e *Engine) FastForwardBranch(target, source, remote string, route Route) bool {
	if !e.plainNames([2]string{"remote", remote}, [2]string{"branch", source}, [2]string{"branch", target}) {
		return false
	}
	to := []string{remote, source + ":refs/heads/" + target}
	if len(route.pushTo) == 0 {
		return e.git(append([]string{"push"}, to...)...)
	}
	guard, err := NewPushGuard(e.gitPath("--git-common-dir"), e.gitPath("--git-path", "hooks"), route)
	if err != nil {
		return e.fail(err.Error())
	}
	defer guard.Close()
	return e.gitEnv(guard.Env, slices.Concat(guard.Config(), guard.Push(), to)...)
}

// gitPath is a folder that `git rev-parse` names, as an absolute path; "" if git fails.
func (e *Engine) gitPath(args ...string) string {
	path := e.output(append([]string{"rev-parse"}, args...)...)
	if path == "" || filepath.IsAbs(path) {
		return path
	}
	return filepath.Join(e.Root, path)
}
