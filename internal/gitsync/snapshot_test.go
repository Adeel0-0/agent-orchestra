package gitsync

import (
	"os"
	"path/filepath"
	"testing"
	"time"
)

func newTestRepo(t *testing.T) string {
	t.Helper()
	repo := t.TempDir()
	git(t, repo, "init", "-q", "-b", "main")
	git(t, repo, "config", "user.email", "t@example.com")
	git(t, repo, "config", "user.name", "t")
	return repo
}

// Snapshot is the tree `git add .` would stage, read without touching the real index.
func TestSnapshotLeavesTheIndexAsItIs(t *testing.T) {
	repo := newTestRepo(t)
	os.WriteFile(filepath.Join(repo, "a.txt"), []byte("1"), 0o644)
	git(t, repo, "add", ".")
	git(t, repo, "commit", "-q", "-m", "a")
	os.WriteFile(filepath.Join(repo, "a.txt"), []byte("2"), 0o644)
	os.WriteFile(filepath.Join(repo, "staged.txt"), []byte("s"), 0o644)
	git(t, repo, "add", "staged.txt")
	os.WriteFile(filepath.Join(repo, "new.txt"), []byte("n"), 0o644)
	index, _ := os.ReadFile(filepath.Join(repo, ".git", "index"))

	snap, ok := New(repo).Snapshot()
	if !ok || snap.Head != git(t, repo, "rev-parse", "HEAD") {
		t.Fatalf("snapshot %+v %v", snap, ok)
	}
	if after, _ := os.ReadFile(filepath.Join(repo, ".git", "index")); string(after) != string(index) {
		t.Fatal("Snapshot changed the real index")
	}
	if staged := git(t, repo, "diff", "--cached", "--name-only"); staged != "staged.txt" {
		t.Fatalf("staged %q", staged)
	}
	git(t, repo, "add", ".")
	if want := git(t, repo, "write-tree"); snap.Tree != want {
		t.Fatalf("tree %s, want %s", snap.Tree, want)
	}
}

func TestSnapshotBeforeTheFirstCommit(t *testing.T) {
	repo := newTestRepo(t)
	os.WriteFile(filepath.Join(repo, "a.txt"), []byte("1"), 0o644)
	snap, ok := New(repo).Snapshot()
	if !ok || snap.Head != "" || snap.Tree == "" {
		t.Fatalf("snapshot %+v %v", snap, ok)
	}
	if _, err := os.Stat(filepath.Join(repo, ".git", "index")); !os.IsNotExist(err) {
		t.Fatalf("Snapshot made a real index: %v", err)
	}
}

// The runtime folder is never staged or fingerprinted, ignored or not: the daemon writes
// its events and lock there after a release.
func TestRuntimeFolderIsLeftOutOfSnapshotAndStaging(t *testing.T) {
	repo := newTestRepo(t)
	os.WriteFile(filepath.Join(repo, "a.txt"), []byte("1"), 0o644)
	e := New(repo)
	e.Exclude = ".orchestra"
	before, ok := e.Snapshot()
	if !ok {
		t.Fatal(e.LastError)
	}
	os.MkdirAll(filepath.Join(repo, ".orchestra"), 0o755)
	os.WriteFile(filepath.Join(repo, ".orchestra", "events.jsonl"), []byte("{}\n"), 0o644)
	if after, _ := e.Snapshot(); after != before {
		t.Fatalf("runtime files changed the snapshot: %+v %+v", before, after)
	}
	if !e.StageAll() {
		t.Fatal(e.LastError)
	}
	if staged := git(t, repo, "diff", "--cached", "--name-only"); staged != "a.txt" {
		t.Fatalf("staged %q", staged)
	}
	if e.StagedTree() != before.Tree {
		t.Fatal("staged tree differs from the snapshot")
	}
	if got := e.ChangedBetween(e.TreeOf("HEAD"), before.Tree); len(got) != 1 || got[0] != "a.txt" {
		t.Fatalf("changed %q", got)
	}
}

// Only new runtime files are left out: a tracked file there (such as a committed
// .orchestra/config.json) is staged like any other.
func TestTrackedFileInTheRuntimeFolderIsStaged(t *testing.T) {
	repo := newTestRepo(t)
	os.MkdirAll(filepath.Join(repo, ".orchestra"), 0o755)
	os.WriteFile(filepath.Join(repo, ".orchestra", "config.json"), []byte("{}"), 0o644)
	git(t, repo, "add", ".")
	git(t, repo, "commit", "-q", "-m", "config")
	os.WriteFile(filepath.Join(repo, ".orchestra", "config.json"), []byte(`{"a":1}`), 0o644)
	os.WriteFile(filepath.Join(repo, ".orchestra", "events.jsonl"), []byte("{}\n"), 0o644)
	e := New(repo)
	e.Exclude = ".orchestra"
	if !e.StageAll() {
		t.Fatal(e.LastError)
	}
	if staged := git(t, repo, "diff", "--cached", "--name-only"); staged != ".orchestra/config.json" {
		t.Fatalf("staged %q", staged)
	}
}

func TestRuntimeFolderIsLeftOutBeforeTheFirstCommit(t *testing.T) {
	repo := newTestRepo(t)
	os.WriteFile(filepath.Join(repo, "a.txt"), []byte("1"), 0o644)
	os.MkdirAll(filepath.Join(repo, ".orchestra"), 0o755)
	os.WriteFile(filepath.Join(repo, ".orchestra", "events.jsonl"), []byte("{}\n"), 0o644)
	e := New(repo)
	e.Exclude = ".orchestra"
	if !e.StageAll() {
		t.Fatal(e.LastError)
	}
	if staged := git(t, repo, "diff", "--cached", "--name-only"); staged != "a.txt" {
		t.Fatalf("staged %q", staged)
	}
}

// UndoCommit removes only the commit it is told about: a branch that moved since is
// left alone.
func TestUndoCommitLeavesABranchThatMoved(t *testing.T) {
	repo := newTestRepo(t)
	os.WriteFile(filepath.Join(repo, "a.txt"), []byte("1"), 0o644)
	git(t, repo, "add", ".")
	git(t, repo, "commit", "-q", "-m", "base")
	base := git(t, repo, "rev-parse", "HEAD")
	git(t, repo, "commit", "-q", "--allow-empty", "-m", "ours")
	ours := git(t, repo, "rev-parse", "HEAD")
	git(t, repo, "commit", "-q", "--allow-empty", "-m", "someone else's")
	theirs := git(t, repo, "rev-parse", "HEAD")
	e := New(repo)
	if e.UndoCommit(ours, base) || e.LastError == "" {
		t.Fatal("undid a commit that is no longer the branch tip")
	}
	if got := git(t, repo, "rev-parse", "HEAD"); got != theirs {
		t.Fatalf("HEAD %s, want %s", got, theirs)
	}
	git(t, repo, "reset", "-q", "--soft", ours)
	if !e.UndoCommit(ours, base) {
		t.Fatal(e.LastError)
	}
	if got := git(t, repo, "rev-parse", "HEAD"); got != base {
		t.Fatalf("HEAD %s, want %s", got, base)
	}
}

// Git compares a file's time with the index's to notice an edit made right after staging.
// The copy must keep the index's time, or that edit is missed.
func TestSnapshotSeesAnEditMadeRightAfterStaging(t *testing.T) {
	repo := newTestRepo(t)
	file, index := filepath.Join(repo, "a.txt"), filepath.Join(repo, ".git", "index")
	os.WriteFile(file, []byte("old"), 0o644)
	// The same second for the file, before and after the edit, and for the index.
	then := time.Now().Add(-time.Hour).Truncate(time.Second)
	os.Chtimes(file, then, then)
	git(t, repo, "add", ".")
	os.WriteFile(file, []byte("new"), 0o644)
	os.Chtimes(file, then, then)
	os.Chtimes(index, then, then)

	// Git also compares the file's change time, which a test can't set.
	git(t, repo, "config", "core.trustctime", "false")
	snap, ok := New(repo).Snapshot()
	if !ok {
		t.Fatal("no snapshot")
	}
	if got := git(t, repo, "cat-file", "-p", snap.Tree+":a.txt"); got != "new" {
		t.Errorf("the snapshot holds %q, want the edited file", got)
	}
}
