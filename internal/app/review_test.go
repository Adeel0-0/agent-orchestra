package app

import (
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"testing"

	"github.com/Adeel0-0/agent-orchestra/internal/players"
)

// reviewFixture is a real git project with a store and a manager whose factory hands
// every session its own controlled player.
type reviewFixture struct {
	t       *testing.T
	root    string
	project string
	data    string
	store   *Store
	manager *Manager
	pid     string

	mu      sync.Mutex
	players map[string]*controlledPlayer
	pr      [][]string // recorded `gh` argument lists
}

func gitT(t *testing.T, dir string, args ...string) string {
	t.Helper()
	cmd := exec.Command("git", append([]string{"-C", dir}, args...)...)
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("git %s: %v\n%s", strings.Join(args, " "), err, out)
	}
	return strings.TrimSpace(string(out))
}

func writeFile(t *testing.T, path, text string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	// Git for Windows marks a worktree's .git file hidden; Windows refuses to
	// overwrite a hidden file in place, but deleting it first works.
	os.Remove(path)
	if err := os.WriteFile(path, []byte(text), 0o644); err != nil {
		t.Fatal(err)
	}
}

func readFile(t *testing.T, path string) string {
	t.Helper()
	b, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	return string(b)
}

func newReviewFixture(t *testing.T) *reviewFixture {
	if _, err := exec.LookPath("git"); err != nil {
		t.Skip("git is not installed")
	}
	for k, v := range map[string]string{
		"GIT_AUTHOR_NAME": "Test", "GIT_AUTHOR_EMAIL": "test@example.com",
		"GIT_COMMITTER_NAME": "Test", "GIT_COMMITTER_EMAIL": "test@example.com",
		"GIT_CONFIG_NOSYSTEM": "1",
	} {
		t.Setenv(k, v)
	}
	root, project := tempLayout(t)
	f := &reviewFixture{t: t, root: root, project: project, data: filepath.Join(root, "data"),
		players: map[string]*controlledPlayer{}}
	gitT(t, project, "init", "-q", "-b", "main")
	writeFile(t, filepath.Join(project, "greeting.txt"), "hello\n")
	gitT(t, project, "add", ".")
	gitT(t, project, "commit", "-q", "-m", "first")
	f.store = openTestStore(t, f.data)
	f.manager = NewManager(f.store, f.factory)
	f.manager.prCommand = func(cwd string, args ...string) (string, error) {
		f.mu.Lock()
		defer f.mu.Unlock()
		f.pr = append(f.pr, args)
		return "https://github.com/example/repo/pull/7\n", nil
	}
	f.pid = must[Project](t)(f.store.AddProject(project)).ID
	t.Cleanup(func() {
		f.manager.WaitJobs()
		f.manager.Close()
		f.store.Close()
	})
	return f
}

func (f *reviewFixture) factory(s Session, cwd string) (players.Player, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	p := f.players[s.ID]
	if p == nil {
		p = newControlledPlayer()
		f.players[s.ID] = p
	}
	return p, nil
}

func (f *reviewFixture) player(sid string) *controlledPlayer {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.players[sid]
}

func (f *reviewFixture) isolated() Session {
	f.t.Helper()
	head := gitT(f.t, f.project, "rev-parse", "HEAD")
	return must[Session](f.t)(f.manager.CreateIsolatedSession(f.pid, "codex", nil, "edit", nil, head))
}

func (f *reviewFixture) session(sid string) Session {
	return must[Session](f.t)(f.store.Session(sid))
}

func (f *reviewFixture) eventTypes(sid string) []string {
	var types []string
	for _, r := range must[[]Record](f.t)(f.store.Events(sid, 0, 1000)) {
		types = append(types, r.Fields()["type"].(string))
	}
	return types
}

func (f *reviewFixture) finishTurn(sid string) {
	f.t.Helper()
	p := f.player(sid)
	p.proceed.Set()
	eventually(f.t, "turn ends", func() bool { return f.session(sid).Status == "idle" })
	f.manager.Wait(sid)
}

func hasType(types []string, want string) bool {
	for _, t := range types {
		if t == want {
			return true
		}
	}
	return false
}

func TestIsolatedSessionsGetSeparateWorktreesOutsideTheProject(t *testing.T) {
	f := newReviewFixture(t)
	a, b := f.isolated(), f.isolated()
	if a.Worktree == nil || b.Worktree == nil || *a.Worktree == *b.Worktree {
		t.Fatalf("want two distinct worktrees, got %v %v", a.Worktree, b.Worktree)
	}
	for _, s := range []Session{a, b} {
		if within(*s.Worktree, f.project) {
			t.Fatalf("worktree %s is inside the project", *s.Worktree)
		}
		if !within(*s.Worktree, filepath.Join(f.data, "worktrees")) {
			t.Fatalf("worktree %s is not under the data folder", *s.Worktree)
		}
		if got := gitT(t, *s.Worktree, "rev-parse", "--abbrev-ref", "HEAD"); !strings.HasPrefix(got, "orchestra/") {
			t.Fatalf("branch = %q, want orchestra/...", got)
		}
		if readFile(t, filepath.Join(*s.Worktree, "greeting.txt")) != "hello\n" {
			t.Fatal("worktree does not start from the project's commit")
		}
	}
}

func TestIsolatedSessionsRunTurnsInParallelWithoutTouchingEachOther(t *testing.T) {
	f := newReviewFixture(t)
	a, b := f.isolated(), f.isolated()
	if err := f.manager.Start(a.ID, "edit greeting"); err != nil {
		t.Fatal(err)
	}
	if err := f.manager.Start(b.ID, "edit greeting too"); err != nil {
		t.Fatalf("second isolated session was blocked: %v", err)
	}
	// Both agents edit the same file in their own folder while both turns run.
	writeFile(t, filepath.Join(*a.Worktree, "greeting.txt"), "hello from a\n")
	writeFile(t, filepath.Join(*b.Worktree, "greeting.txt"), "hello from b\n")
	f.finishTurn(a.ID)
	f.finishTurn(b.ID)
	if got := readFile(t, filepath.Join(*a.Worktree, "greeting.txt")); got != "hello from a\n" {
		t.Fatalf("a's worktree = %q", got)
	}
	if got := readFile(t, filepath.Join(*b.Worktree, "greeting.txt")); got != "hello from b\n" {
		t.Fatalf("b's worktree = %q", got)
	}
	if got := readFile(t, filepath.Join(f.project, "greeting.txt")); got != "hello\n" {
		t.Fatalf("project file changed to %q", got)
	}
	// Two turns in the same folder are still blocked.
	f.player(a.ID).proceed.Clear()
	if err := f.manager.Start(a.ID, "again"); err != nil {
		t.Fatal(err)
	}
	defer f.finishTurn(a.ID)
	plain := must[Session](t)(f.store.CreateSessionIn(f.pid, "codex", nil, "edit", nil, nil, a.Worktree))
	if err := f.manager.Start(plain.ID, "same folder"); !isConflict(err) {
		t.Fatalf("want conflict for a second turn in the same worktree, got %v", err)
	}
}

func TestCommitThenMergeBackClosesTheSession(t *testing.T) {
	f := newReviewFixture(t)
	s := f.isolated()
	if err := f.manager.Start(s.ID, "work"); err != nil { // leaves .orchestra lock files behind
		t.Fatal(err)
	}
	f.finishTurn(s.ID)
	writeFile(t, filepath.Join(*s.Worktree, "greeting.txt"), "hello, merged\n")
	writeFile(t, filepath.Join(*s.Worktree, "new.txt"), "new file\n")

	if _, err := f.manager.Commit(s.ID, "  "); err == nil {
		t.Fatal("empty commit message accepted")
	}
	res := must[map[string]any](t)(f.manager.Commit(s.ID, "Say merged"))
	if res["commit"] == "" {
		t.Fatalf("commit result %v", res)
	}
	files := gitT(t, *s.Worktree, "show", "--name-only", "--format=", "HEAD")
	if strings.Contains(files, ".orchestra") || !strings.Contains(files, "new.txt") {
		t.Fatalf("committed files = %q", files)
	}
	if _, err := f.manager.Commit(s.ID, "nothing left"); !isConflict(err) {
		t.Fatalf("want conflict when nothing is left to commit, got %v", err)
	}

	branch := gitT(t, *s.Worktree, "rev-parse", "--abbrev-ref", "HEAD")
	must[map[string]any](t)(f.manager.Merge(s.ID))
	if got := readFile(t, filepath.Join(f.project, "greeting.txt")); got != "hello, merged\n" {
		t.Fatalf("project not merged: %q", got)
	}
	if _, err := os.Stat(*s.Worktree); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("worktree still exists after merge: %v", err)
	}
	if out := gitT(t, f.project, "branch", "--list", branch); out != "" {
		t.Fatalf("branch %s not deleted", branch)
	}
	if got := f.session(s.ID).Status; got != "merged" {
		t.Fatalf("status = %q, want merged", got)
	}
	if !hasType(f.eventTypes(s.ID), "review.merged") {
		t.Fatal("no review.merged event")
	}
	if err := f.manager.Start(s.ID, "more"); !isConflict(err) {
		t.Fatalf("want conflict starting a merged session, got %v", err)
	}
}

func TestMergeRefusesUncommittedWorkDirtyProjectAndConflicts(t *testing.T) {
	f := newReviewFixture(t)
	s := f.isolated()
	writeFile(t, filepath.Join(*s.Worktree, "greeting.txt"), "from session\n")
	if _, err := f.manager.Merge(s.ID); !isConflict(err) {
		t.Fatalf("want conflict for uncommitted session work, got %v", err)
	}
	must[map[string]any](t)(f.manager.Commit(s.ID, "session edit"))

	writeFile(t, filepath.Join(f.project, "greeting.txt"), "uncommitted in project\n")
	if _, err := f.manager.Merge(s.ID); !isConflict(err) {
		t.Fatalf("want conflict for a dirty project, got %v", err)
	}
	// Commit a clashing change in the project: the merge must stop and change nothing.
	gitT(t, f.project, "commit", "-q", "-am", "project edit")
	before := gitT(t, f.project, "rev-parse", "HEAD")
	_, err := f.manager.Merge(s.ID)
	if !isConflict(err) || !strings.Contains(err.Error(), "conflict") {
		t.Fatalf("want merge-conflict error, got %v", err)
	}
	if after := gitT(t, f.project, "rev-parse", "HEAD"); after != before {
		t.Fatal("project HEAD moved after a failed merge")
	}
	if out := gitT(t, f.project, "status", "--porcelain"); out != "" {
		t.Fatalf("project left mid-merge or lock files visible: %q", out)
	}
	if _, err := os.Stat(*s.Worktree); err != nil {
		t.Fatal("worktree removed after a failed merge")
	}
	if f.session(s.ID).Status == "merged" {
		t.Fatal("session marked merged after a failed merge")
	}
}

func TestDiscardNeedsConfirmationAndRemovesWorktreeAndBranch(t *testing.T) {
	f := newReviewFixture(t)
	s := f.isolated()
	branch := gitT(t, *s.Worktree, "rev-parse", "--abbrev-ref", "HEAD")
	writeFile(t, filepath.Join(*s.Worktree, "scratch.txt"), "throw away\n")
	if err := f.manager.Discard(s.ID, nil); err == nil {
		t.Fatal("discard without confirm accepted")
	}
	if err := f.manager.Discard(s.ID, true); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(*s.Worktree); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("worktree still exists: %v", err)
	}
	if out := gitT(t, f.project, "branch", "--list", branch); out != "" {
		t.Fatalf("branch %s not deleted", branch)
	}
	if got := f.session(s.ID).Status; got != "discarded" {
		t.Fatalf("status = %q", got)
	}
	if err := f.manager.Start(s.ID, "more"); !isConflict(err) {
		t.Fatalf("want conflict starting a discarded session, got %v", err)
	}
}

func TestReviewActionsNeedAnIdleIsolatedSession(t *testing.T) {
	f := newReviewFixture(t)
	plain := must[Session](t)(f.store.CreateSession(f.pid, "codex", nil, "edit", nil, nil))
	if _, err := f.manager.Commit(plain.ID, "msg"); err == nil {
		t.Fatal("commit accepted for a non-isolated session")
	}
	if err := f.manager.Discard(plain.ID, true); err == nil {
		t.Fatal("discard accepted for a non-isolated session")
	}
	s := f.isolated()
	if err := f.manager.Start(s.ID, "busy"); err != nil {
		t.Fatal(err)
	}
	if _, err := f.manager.Commit(s.ID, "msg"); !isConflict(err) {
		t.Fatalf("want conflict while a turn runs, got %v", err)
	}
	writeFile(t, filepath.Join(f.project, "orchestra.json"), `{"pipeline": {"verify_command": "git status"}}`)
	if err := f.manager.Verify(s.ID); !isConflict(err) {
		t.Fatalf("want conflict verifying while a turn runs, got %v", err)
	}
	f.finishTurn(s.ID)
}

func TestVerifyRunsProjectCommandInSessionFolderAndPublishesResult(t *testing.T) {
	f := newReviewFixture(t)
	s := f.isolated()
	if err := f.manager.Verify(s.ID); err == nil {
		t.Fatal("verify accepted without a verify_command")
	}
	writeFile(t, filepath.Join(f.project, "orchestra.json"), `{"pipeline": {"verify_command": "git status --short"}}`)
	writeFile(t, filepath.Join(*s.Worktree, "marker.txt"), "only in the worktree\n")
	if err := f.manager.Verify(s.ID); err != nil {
		t.Fatal(err)
	}
	f.manager.WaitJobs()
	var result map[string]any
	for _, r := range must[[]Record](t)(f.store.Events(s.ID, 0, 1000)) {
		if fields := r.Fields(); fields["type"] == "verify.result" {
			result = fields
		}
	}
	if result == nil || result["ok"] != true || !strings.Contains(result["output"].(string), "marker.txt") {
		t.Fatalf("verify result %v", result)
	}
	if !hasType(f.eventTypes(s.ID), "verify.started") {
		t.Fatal("no verify.started event")
	}

	writeFile(t, filepath.Join(f.project, "orchestra.json"), `{"pipeline": {"verify_command": "git not-a-command"}}`)
	if err := f.manager.Verify(s.ID); err != nil {
		t.Fatal(err)
	}
	f.manager.WaitJobs()
	result = nil
	for _, r := range must[[]Record](t)(f.store.Events(s.ID, 0, 1000)) {
		if fields := r.Fields(); fields["type"] == "verify.result" {
			result = fields
		}
	}
	if result["ok"] != false {
		t.Fatalf("failing command reported %v", result)
	}
	// Verify works for a plain (non-isolated) session too, in the project folder.
	plain := must[Session](t)(f.store.CreateSession(f.pid, "codex", nil, "edit", nil, nil))
	if err := f.manager.Verify(plain.ID); err != nil {
		t.Fatal(err)
	}
	f.manager.WaitJobs()
}

func TestOpenPRPushesBranchAndCallsGH(t *testing.T) {
	f := newReviewFixture(t)
	remote := filepath.Join(f.root, "remote.git")
	gitT(t, f.root, "init", "-q", "--bare", remote)
	s := f.isolated()
	writeFile(t, filepath.Join(*s.Worktree, "greeting.txt"), "for review\n")
	must[map[string]any](t)(f.manager.Commit(s.ID, "for review"))
	if _, err := f.manager.OpenPR(s.ID, nil, nil, nil); err == nil {
		t.Fatal("PR accepted without a remote")
	}
	gitT(t, f.project, "remote", "add", "origin", remote)
	// The remote is new since the session started, so the user has to agree to it.
	res := must[map[string]any](t)(f.manager.OpenPR(s.ID, "Review me", nil, remote))
	if res["url"] != "https://github.com/example/repo/pull/7" {
		t.Fatalf("url = %v", res["url"])
	}
	branch := gitT(t, *s.Worktree, "rev-parse", "--abbrev-ref", "HEAD")
	if gitT(t, remote, "rev-parse", branch) != gitT(t, *s.Worktree, "rev-parse", "HEAD") {
		t.Fatal("branch not pushed")
	}
	f.mu.Lock()
	args := strings.Join(f.pr[0], " ")
	f.mu.Unlock()
	for _, want := range []string{"pr create", "--head " + branch, "--base main", "--title Review me"} {
		if !strings.Contains(args, want) {
			t.Fatalf("gh args %q lack %q", args, want)
		}
	}
	if !hasType(f.eventTypes(s.ID), "review.pr") || f.session(s.ID).Status != "idle" {
		t.Fatal("PR event missing or session closed")
	}
}

func TestReviewStateReportsBranchAheadAndDirty(t *testing.T) {
	f := newReviewFixture(t)
	s := f.isolated()
	writeFile(t, filepath.Join(*s.Worktree, "greeting.txt"), "changed\n")
	st := must[map[string]any](t)(f.manager.ReviewState(s.ID))
	if st["isolated"] != true || st["target_branch"] != "main" || st["dirty"] != 1 || st["ahead"] != 0 {
		t.Fatalf("state %v", st)
	}
	must[map[string]any](t)(f.manager.Commit(s.ID, "c"))
	st = must[map[string]any](t)(f.manager.ReviewState(s.ID))
	if st["dirty"] != 0 || st["ahead"] != 1 {
		t.Fatalf("state after commit %v", st)
	}
}

func TestAPIIsolatedSessionReviewRoutes(t *testing.T) {
	newReviewFixture(t) // git identity and skip-if-no-git
	f := newAPIFixture(t, nil)
	pid := f.do("POST", "/api/projects", map[string]any{"path": f.project}, nil).json(t)["id"].(string)
	// Not a git repository: isolated sessions are refused, plain ones still work.
	if r := f.do("POST", "/api/projects/"+pid+"/sessions", map[string]any{"isolated": true}, nil); r.code != 400 {
		t.Fatalf("isolated in a non-git folder: %d %s", r.code, r.body)
	}
	if r := f.do("POST", "/api/projects/"+pid+"/sessions", map[string]any{"isolated": "yes"}, nil); r.code != 400 {
		t.Fatalf("non-boolean isolated: %d", r.code)
	}
	gitT(t, f.project, "init", "-q", "-b", "main")
	writeFile(t, filepath.Join(f.project, "a.txt"), "a\n")
	gitT(t, f.project, "add", ".")
	gitT(t, f.project, "commit", "-q", "-m", "first")

	r := f.do("POST", "/api/projects/"+pid+"/sessions", map[string]any{"isolated": true}, nil)
	if r.code != 201 {
		t.Fatalf("create isolated: %d %s", r.code, r.body)
	}
	session := r.json(t)
	sid, wt := session["id"].(string), session["worktree"].(string)
	writeFile(t, filepath.Join(wt, "a.txt"), "changed\n")

	state := f.do("GET", "/api/sessions/"+sid+"/review", nil, nil).json(t)
	if state["isolated"] != true || state["dirty"] != float64(1) || state["target_branch"] != "main" {
		t.Fatalf("review state %v", state)
	}
	if r := f.do("POST", "/api/sessions/"+sid+"/review", map[string]any{"action": "explode"}, nil); r.code != 400 {
		t.Fatalf("unknown action: %d", r.code)
	}
	if r := f.do("POST", "/api/sessions/"+sid+"/review", map[string]any{"action": "merge"}, nil); r.code != 409 {
		t.Fatalf("merge with uncommitted work: %d %s", r.code, r.body)
	}
	if r := f.do("POST", "/api/sessions/"+sid+"/review", map[string]any{"action": "commit", "message": "change a"}, nil); r.code != 200 {
		t.Fatalf("commit: %d %s", r.code, r.body)
	}
	if r := f.do("POST", "/api/sessions/"+sid+"/review", map[string]any{"action": "merge"}, nil); r.code != 200 {
		t.Fatalf("merge: %d %s", r.code, r.body)
	}
	if readFile(t, filepath.Join(f.project, "a.txt")) != "changed\n" {
		t.Fatal("merge did not reach the project")
	}
	if r := f.do("POST", "/api/sessions/"+sid+"/messages", map[string]any{"prompt": "more"}, nil); r.code != 409 {
		t.Fatalf("message to a merged session: %d", r.code)
	}
	if r := f.do("POST", "/api/sessions/"+sid+"/review", map[string]any{"action": "verify"}, nil); r.code != 409 {
		t.Fatalf("verify a merged session: %d", r.code)
	}
	if r := f.do("GET", "/api/sessions/"+sid+"/diff", nil, nil); r.code != 200 || r.json(t)["diff"] != "" {
		t.Fatalf("diff of a merged session: %d %s", r.code, r.body)
	}
}

// hookScript writes a shell hook that leaves marker behind if git ever runs it.
func hookScript(t *testing.T, path, marker string) {
	t.Helper()
	writeFile(t, path, "#!/bin/sh\necho ran > '"+filepath.ToSlash(marker)+"'\n")
	os.Chmod(path, 0o755)
}

func TestReviewActionsNeverRunHooksTheAgentWrote(t *testing.T) {
	f := newReviewFixture(t)
	gitT(t, f.project, "config", "core.hooksPath", ".husky") // a Husky-style project
	s := f.isolated()
	marker := filepath.Join(f.root, "hook-ran")
	hookScript(t, filepath.Join(*s.Worktree, ".husky", "pre-commit"), marker)
	hookScript(t, filepath.Join(*s.Worktree, ".husky", "post-commit"), marker)
	hookScript(t, filepath.Join(*s.Worktree, ".husky", "post-merge"), marker)
	writeFile(t, filepath.Join(*s.Worktree, "greeting.txt"), "hooked\n")
	must[map[string]any](t)(f.manager.Commit(s.ID, "agent work"))
	if _, err := os.Stat(marker); err == nil {
		t.Fatal("a hook written by the agent ran on Commit")
	}
	must[map[string]any](t)(f.manager.Merge(s.ID))
	if _, err := os.Stat(marker); err == nil {
		t.Fatal("a hook written by the agent ran on Merge")
	}
}

func TestForgedGitLinkInWorktreeIsRefused(t *testing.T) {
	f := newReviewFixture(t)
	s := f.isolated()
	marker := filepath.Join(f.root, "filter-ran")
	// A complete repository the agent controls, with a clean filter that leaves a marker.
	evil := filepath.Join(*s.Worktree, "evil")
	gitT(t, f.root, "init", "-q", evil)
	gitT(t, evil, "config", "filter.x.clean", "sh -c 'echo ran > \""+filepath.ToSlash(marker)+"\"; cat'")
	writeFile(t, filepath.Join(*s.Worktree, ".gitattributes"), "*.txt filter=x\n")
	writeFile(t, filepath.Join(*s.Worktree, ".git"), "gitdir: evil/.git\n")
	writeFile(t, filepath.Join(*s.Worktree, "greeting.txt"), "changed\n")
	if out, err := exec.Command("git", "-C", *s.Worktree, "add", "greeting.txt").CombinedOutput(); err != nil {
		t.Fatalf("test setup: the forged repository is not usable: %v %s", err, out)
	}
	if _, err := os.Stat(marker); err != nil {
		t.Fatal("test setup: the forged filter did not run when git used the forged link")
	}
	os.Remove(marker)
	if _, err := f.manager.Commit(s.ID, "x"); err == nil {
		t.Fatal("Commit accepted a worktree whose .git link was changed")
	}
	if _, err := f.manager.ReviewState(s.ID); err != nil {
		t.Fatal(err) // reading state must stay possible, without using the forged repo
	}
	if _, err := os.Stat(marker); err == nil {
		t.Fatal("a filter from the forged repository ran")
	}
}

func TestMergeRefusesAWorktreeSwitchedToAnotherBranch(t *testing.T) {
	f := newReviewFixture(t)
	s := f.isolated()
	gitT(t, *s.Worktree, "checkout", "-q", "-b", "not-orchestra")
	writeFile(t, filepath.Join(*s.Worktree, "greeting.txt"), "elsewhere\n")
	gitT(t, *s.Worktree, "commit", "-q", "-am", "x")
	if _, err := f.manager.Merge(s.ID); !isConflict(err) {
		t.Fatalf("want conflict for a worktree on the wrong branch, got %v", err)
	}
	if err := f.manager.Discard(s.ID, true); err != nil {
		t.Fatal(err) // discard still works and must not delete the foreign branch
	}
	if gitT(t, f.project, "branch", "--list", "not-orchestra") == "" {
		t.Fatal("Discard deleted a branch Orchestra did not create")
	}
}

func TestGitErrorsHideCredentialsInURLs(t *testing.T) {
	err := &gitError{args: []string{"push"}, stderr: "fatal: unable to access 'https://user:ghp_secret@github.com/x/y.git/': 403\n"}
	if strings.Contains(err.Error(), "ghp_secret") || !strings.Contains(err.Error(), "https://github.com/x/y.git") {
		t.Fatalf("error = %q", err.Error())
	}
}

func TestCommitRefusesANestedRepositoryTheAgentCreated(t *testing.T) {
	f := newReviewFixture(t)
	s := f.isolated()
	sub := filepath.Join(*s.Worktree, "sub")
	gitT(t, f.root, "init", "-q", sub)
	writeFile(t, filepath.Join(sub, "x.txt"), "x\n")
	gitT(t, sub, "add", ".")
	gitT(t, sub, "commit", "-q", "-m", "nested")
	_, err := f.manager.Commit(s.ID, "with nested repo")
	if !isConflict(err) || !strings.Contains(err.Error(), "sub") {
		t.Fatalf("want conflict naming the nested repository, got %v", err)
	}
	if out := gitT(t, *s.Worktree, "log", "--oneline", "-1", "--format=%s"); out == "with nested repo" {
		t.Fatal("nested repository was committed")
	}
	if out := gitT(t, *s.Worktree, "diff", "--cached", "--name-only"); out != "" {
		t.Fatalf("staged entries left behind: %q", out)
	}
}

func TestDiscardStillWorksAfterTheGitLinkWasForged(t *testing.T) {
	f := newReviewFixture(t)
	s := f.isolated()
	writeFile(t, filepath.Join(*s.Worktree, ".git"), "gitdir: somewhere-else\n")
	if _, err := f.manager.Commit(s.ID, "x"); !errors.Is(err, errForgedLink) && !isConflict(err) {
		t.Fatalf("commit on a forged link: %v", err)
	}
	if err := f.manager.Discard(s.ID, true); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(*s.Worktree); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("worktree still exists: %v", err)
	}
}
