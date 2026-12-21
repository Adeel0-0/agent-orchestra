package daemon

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/Adeel0-0/agent-orchestra/internal/config"
	"github.com/Adeel0-0/agent-orchestra/internal/model"
)

// S01 (migration review): a finished handoff must publish only the work it handed off.
// Agent A completes; before the daemon's next tick, agent B claims, edits and pauses.
// A's queued handoff must not commit or push B's unfinished work, and must not report
// success for it.
func TestCompleteHandoffDoesNotPublishALaterWritersWork(t *testing.T) {
	f := newRemoteRepo(t)
	d := f.pushingDaemon()
	f.agentFinishes(d, "complete") // A: feature.py, complete
	if ok, err := Claim(d.Locks, d.Bus, "TASK-2", "codex", "", 1800, false); !ok || err != nil {
		t.Fatalf("claim: %v %v", ok, err)
	}
	os.WriteFile(filepath.Join(f.repo, "half_done.py"), []byte("def half(): ...\n"), 0o644)
	if res, err := Release(d.Locks, d.Bus, "codex", "paused", "", false, d.Git); !res.Released || err != nil {
		t.Fatalf("release: %+v %v", res, err)
	}
	tick(t, d)

	for _, ref := range []string{"main", "go-backend"} {
		files := git(t, f.origin, "ls-tree", "-r", "--name-only", f.originSHA(ref))
		if strings.Contains(files, "half_done.py") {
			t.Errorf("origin %s holds B's paused work: %s", ref, files)
		}
	}
	if files := git(t, f.repo, "ls-tree", "-r", "--name-only", "HEAD"); strings.Contains(files, "half_done.py") {
		t.Errorf("B's paused work was committed: %s", files)
	}
	if n := len(eventsOf(d, model.GitSynced)) + len(eventsOf(d, model.GitCommitted)); n != 0 {
		t.Errorf("a commit or sync was reported for a tree A did not hand off (%d events)", n)
	}
}

// skipReasons lists the reasons of the daemon's handoff_skipped events.
func skipReasons(d *Daemon) []string {
	reasons := []string{}
	for _, e := range eventsOf(d, model.CustomEvent) {
		if e.Payload["action"] == "handoff_skipped" {
			reasons = append(reasons, e.Payload["reason"].(string))
		}
	}
	return reasons
}

// nothingPublished fails unless HEAD and the remote still point at the base commit and
// no commit or sync was reported.
func nothingPublished(t *testing.T, f *remoteFixture, d *Daemon) {
	t.Helper()
	if f.head() != f.baseSHA || f.originSHA("main") != f.baseSHA || f.originSHA("go-backend") != f.baseSHA {
		t.Errorf("published: head %s origin main %s go-backend %s", f.head(), f.originSHA("main"), f.originSHA("go-backend"))
	}
	if n := len(eventsOf(d, model.GitSynced)) + len(eventsOf(d, model.GitCommitted)); n != 0 {
		t.Errorf("%d commit or sync events", n)
	}
}

func TestLaterWritersHandoffIsSkippedAsTreeChanged(t *testing.T) {
	f := newRemoteRepo(t)
	d := f.pushingDaemon()
	f.agentFinishes(d, "complete")
	Claim(d.Locks, d.Bus, "TASK-2", "codex", "", 1800, false)
	os.WriteFile(filepath.Join(f.repo, "half_done.py"), []byte("x\n"), 0o644)
	Release(d.Locks, d.Bus, "codex", "paused", "", false, d.Git)
	tick(t, d)
	nothingPublished(t, f, d)
	if got := strings.Join(skipReasons(d), ","); got != "tree_changed,policy" {
		t.Errorf("skip reasons %q", got)
	}
	if n := len(eventsOf(d, model.VerificationStarted)); n != 0 {
		t.Errorf("verification ran %d times for a superseded handoff", n)
	}
}

func TestEditWithoutAClaimAfterACompleteHandoffIsNotPublished(t *testing.T) {
	f := newRemoteRepo(t)
	d := f.pushingDaemon()
	f.agentFinishes(d, "complete")
	os.WriteFile(filepath.Join(f.repo, "feature.py"), []byte("def feature(): return 'changed'\n"), 0o644)
	tick(t, d)
	nothingPublished(t, f, d)
	if got := strings.Join(skipReasons(d), ","); got != "tree_changed" {
		t.Errorf("skip reasons %q", got)
	}
}

func TestCommitAfterACompleteHandoffIsNotPublished(t *testing.T) {
	f := newRemoteRepo(t)
	d := f.pushingDaemon()
	f.agentFinishes(d, "complete")
	// Same files, another HEAD: an empty commit made after the handoff.
	git(t, f.repo, "commit", "-q", "--allow-empty", "-m", "later")
	later := f.head()
	tick(t, d)
	if f.head() != later || f.originSHA("main") != f.baseSHA {
		t.Errorf("published: head %s origin %s", f.head(), f.originSHA("main"))
	}
	if got := strings.Join(skipReasons(d), ","); got != "tree_changed" {
		t.Errorf("skip reasons %q", got)
	}
}

func TestTreeChangedDuringVerificationIsNotPublished(t *testing.T) {
	f := newRemoteRepo(t)
	d := f.pushingDaemon()
	t.Setenv(helperEnv, "verify-edits")
	f.agentFinishes(d, "complete")
	tick(t, d)
	nothingPublished(t, f, d)
	if fails := syncFailures(d); len(fails) != 1 || fails[0] != "tree" {
		t.Errorf("sync failures %v", fails)
	}
	if d.State != model.Error {
		t.Errorf("state %s", d.State)
	}
}

func TestHandoffWithoutASnapshotIsNotPublishedInAGitWorkspace(t *testing.T) {
	f := newRemoteRepo(t)
	d := f.pushingDaemon()
	os.WriteFile(filepath.Join(f.repo, "feature.py"), []byte("x\n"), 0o644)
	Claim(d.Locks, d.Bus, "TASK-1", "claude", "", 1800, false)
	// What an older program (or a hand-written event) sends: no snapshot.
	Release(d.Locks, d.Bus, "claude", "complete", "", false, nil)
	tick(t, d)
	nothingPublished(t, f, d)
	if got := strings.Join(skipReasons(d), ","); got != "tree_unknown" {
		t.Errorf("skip reasons %q", got)
	}
}

func TestReleaseRecordsTheHandedOffTree(t *testing.T) {
	f := newRepo(t)
	d := f.daemon("verify-lock-held")
	f.agentFinishes(d, "complete")
	h := eventsOf(d, model.HandoffRequest)
	snap, _ := h[len(h)-1].Payload["snapshot"].(map[string]any)
	if snap["head"] != f.baseSHA {
		t.Errorf("snapshot head %v, want %s", snap["head"], f.baseSHA)
	}
	// The tree `git add .` stages, read without touching the real index.
	if staged := git(t, f.repo, "diff", "--cached", "--name-only"); staged != "" {
		t.Errorf("release staged %q", staged)
	}
	git(t, f.repo, "add", ".")
	if want := git(t, f.repo, "write-tree"); snap["tree"] != want {
		t.Errorf("snapshot tree %v, want %s", snap["tree"], want)
	}
}

func TestReleaseOutsideAGitWorkspaceRecordsNoSnapshot(t *testing.T) {
	dir := t.TempDir()
	cfg := config.Default()
	cfg.WorkspaceRoot = dir
	d, err := New(cfg)
	if err != nil {
		t.Fatal(err)
	}
	Claim(d.Locks, d.Bus, "TASK-1", "claude", "", 1800, false)
	Release(d.Locks, d.Bus, "claude", "complete", "", false, d.Git)
	h := eventsOf(d, model.HandoffRequest)
	if _, has := h[len(h)-1].Payload["snapshot"]; has {
		t.Errorf("snapshot recorded outside git: %v", h[len(h)-1].Payload)
	}
}

// A project that doesn't ignore the runtime folder still ships: the events and lock the
// daemon writes after the release are not part of the handed-off tree, nor committed.
func TestHandoffShipsWhenTheRuntimeFolderIsNotIgnored(t *testing.T) {
	f := newRemoteRepo(t)
	git(t, f.repo, "rm", "-q", ".gitignore")
	git(t, f.repo, "commit", "-q", "-m", "no ignore")
	git(t, f.repo, "push", "-q", "origin", "main", "main:go-backend")
	d := f.pushingDaemon()
	f.agentFinishes(d, "complete")
	tick(t, d)
	if got := skipReasons(d); len(got) != 0 {
		t.Fatalf("skipped: %v; sync failures %v", got, syncFailures(d))
	}
	files := git(t, f.repo, "ls-tree", "-r", "--name-only", "HEAD")
	if files != "feature.py" {
		t.Fatalf("committed %q", files)
	}
	if f.originSHA("main") != f.head() {
		t.Fatal("not pushed")
	}
}

// The owner's rule: verification must not change files that would be committed, and the
// failure names them.
func TestChangeDuringVerificationNamesTheFiles(t *testing.T) {
	f := newRemoteRepo(t)
	d := f.pushingDaemon()
	t.Setenv(helperEnv, "verify-edits")
	f.agentFinishes(d, "complete")
	tick(t, d)
	fails := eventsOf(d, model.GitSyncFailed)
	if len(fails) != 1 || !strings.Contains(fails[0].Payload["error"].(string), "sneaky.py") {
		t.Fatalf("GIT_SYNC_FAILED %+v", fails)
	}
}

// A commit hook that stages more files changes what is committed: the commit is undone
// and nothing is pushed.
func TestCommitHookThatAddsFilesIsUndone(t *testing.T) {
	f := newRemoteRepo(t)
	d := f.pushingDaemon()
	hook := filepath.Join(f.repo, ".git", "hooks", "pre-commit")
	os.WriteFile(hook, []byte("#!/bin/sh\necho extra > extra.txt\ngit add extra.txt\n"), 0o755)
	f.agentFinishes(d, "complete")
	tick(t, d)
	nothingPublished(t, f, d)
	if fails := syncFailures(d); len(fails) != 1 || fails[0] != "tree" {
		t.Fatalf("sync failures %v", fails)
	}
}

// A release that could not record the tree says so: the daemon will not ship it.
func TestReleaseReportsAMissingSnapshot(t *testing.T) {
	f := newRepo(t)
	d := f.daemon("verify-lock-held")
	Claim(d.Locks, d.Bus, "TASK-1", "claude", "", 1800, false)
	os.WriteFile(filepath.Join(f.repo, ".git", "index"), []byte("not an index"), 0o644)
	res, err := Release(d.Locks, d.Bus, "claude", "complete", "", false, d.Git)
	if err != nil || !res.Released || !res.NoSnapshot {
		t.Fatalf("release %+v %v", res, err)
	}
}
