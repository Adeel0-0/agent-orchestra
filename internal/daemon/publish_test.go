package daemon

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/Adeel0-0/agent-orchestra/internal/model"
)

// The daemon publishes exactly the commit it made from a handoff, never "whatever main is
// now": someone who ignores the writer lock can commit at any moment. Each test makes that
// commit at one step of the sync, from a hook that git runs there.

// sneak is a script that commits a file on main once, as someone ignoring the lock would.
func (f *remoteFixture) sneak() string {
	return "#!/bin/sh\n" +
		"unset GIT_DIR GIT_INDEX_FILE GIT_WORK_TREE GIT_PREFIX GIT_QUARANTINE_PATH GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES\n" +
		"cd '" + filepath.ToSlash(f.repo) + "' || exit 1\n" +
		"if [ ! -e .git/sneaked ]; then\n" +
		"  : > .git/sneaked\n" +
		"  echo x > unclaimed.txt\n" +
		"  git add unclaimed.txt && git commit -q -m unclaimed\n" +
		"fi\n"
}

func writeScript(t *testing.T, path, text string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(text), 0o755); err != nil {
		t.Fatal(err)
	}
}

// unclaimedStaysHere fails if the other writer's commit left this computer, or was lost.
func (f *remoteFixture) unclaimedStaysHere(t *testing.T) {
	t.Helper()
	for _, ref := range []string{"main", "go-backend"} {
		if files := git(t, f.origin, "ls-tree", "-r", "--name-only", f.originSHA(ref)); strings.Contains(files, "unclaimed.txt") {
			t.Errorf("origin %s received a commit nobody handed off: %s", ref, files)
		}
	}
	if subjects := git(t, f.repo, "log", "--format=%s", "main"); !strings.Contains(subjects, "unclaimed") {
		t.Errorf("the other writer's commit is gone from main:\n%s", subjects)
	}
}

// theirsOnOrigin pushes someone else's commit to origin and returns it.
func (f *remoteFixture) theirsOnOrigin(t *testing.T, name string) string {
	t.Helper()
	other := filepath.Join(t.TempDir(), "other")
	git(t, f.repo, "clone", "-q", f.origin, other)
	git(t, other, "config", "user.email", "other@example.com")
	git(t, other, "config", "user.name", "other")
	os.WriteFile(filepath.Join(other, name), []byte("theirs\n"), 0o644)
	git(t, other, "add", ".")
	git(t, other, "commit", "-q", "-m", "theirs")
	git(t, other, "push", "-q", "origin", "main")
	return f.originSHA("main")
}

func TestCommitMadeDuringTheFetchIsNotPublished(t *testing.T) {
	f := newRemoteRepo(t)
	d := f.pushingDaemon()
	// git runs this in place of the remote's upload-pack, so it runs during the fetch.
	script := filepath.Join(t.TempDir(), "upload-pack")
	writeScript(t, script, f.sneak()+"exec git-upload-pack \"$@\"\n")
	git(t, f.repo, "config", "remote.origin.uploadpack", "'"+filepath.ToSlash(script)+"'")
	f.agentFinishes(d, "complete")
	tick(t, d)
	f.unclaimedStaysHere(t)
	// The handed-off work itself is fine, and is published.
	if fails := syncFailures(d); len(fails) != 0 {
		t.Fatalf("sync failures %v: %s", fails, syncError(d))
	}
	want := git(t, f.repo, "rev-parse", "main~1")
	if f.originSHA("main") != want || f.originSHA("go-backend") != want {
		t.Errorf("origin main %s go-backend %s, want the handed-off commit %s", f.originSHA("main"), f.originSHA("go-backend"), want)
	}
}

func TestCommitMadeBetweenThePushesIsNotPublished(t *testing.T) {
	f := newRemoteRepo(t)
	d := f.pushingDaemon()
	writeScript(t, filepath.Join(f.origin, "hooks", "post-receive"), f.sneak())
	f.agentFinishes(d, "complete")
	tick(t, d)
	f.unclaimedStaysHere(t)
	if f.originSHA("go-backend") != f.originSHA("main") || f.originSHA("main") == f.baseSHA {
		t.Errorf("origin main %s go-backend %s", f.originSHA("main"), f.originSHA("go-backend"))
	}
}

// A commit slipped in just before the daemon's own leaves the right files on the wrong
// parent.
func TestCommitMadeJustBeforeTheDaemonsIsNotPublished(t *testing.T) {
	f := newRemoteRepo(t)
	d := f.pushingDaemon()
	// Moves main to an empty commit; the daemon's commit then goes on top of it.
	writeScript(t, filepath.Join(f.repo, ".git", "hooks", "pre-commit"),
		"#!/bin/sh\nc=$(git commit-tree -p HEAD -m unclaimed 'HEAD^{tree}') && git update-ref HEAD \"$c\"\n")
	f.agentFinishes(d, "complete")
	tick(t, d)
	if f.originSHA("main") != f.baseSHA || f.originSHA("go-backend") != f.baseSHA {
		t.Errorf("pushed: main %s go-backend %s", f.originSHA("main"), f.originSHA("go-backend"))
	}
	// Git may notice the move itself ("commit"); otherwise the daemon does ("tree").
	if fails := syncFailures(d); len(fails) != 1 || (fails[0] != "tree" && fails[0] != "commit") {
		t.Errorf("sync failures %v: %s", fails, syncError(d))
	}
}

func TestCommitMadeJustAfterTheDaemonsIsNotPublished(t *testing.T) {
	f := newRemoteRepo(t)
	d := f.pushingDaemon()
	writeScript(t, filepath.Join(f.repo, ".git", "hooks", "post-commit"),
		"#!/bin/sh\nc=$(git commit-tree -p HEAD -m unclaimed 'HEAD^{tree}') && git update-ref HEAD \"$c\"\n")
	f.agentFinishes(d, "complete")
	tick(t, d)
	if f.originSHA("main") != f.baseSHA {
		t.Errorf("pushed: main %s", f.originSHA("main"))
	}
	if fails := syncFailures(d); len(fails) != 1 || fails[0] != "tree" || !strings.Contains(syncError(d), "HEAD moved") {
		t.Errorf("sync failures %v: %s", fails, syncError(d))
	}
}

// Someone else pushed first: the handed-off commit goes on top, here and on origin.
func TestHandoffIsRebasedOntoTheRemotesNewCommits(t *testing.T) {
	f := newRemoteRepo(t)
	theirs := f.theirsOnOrigin(t, "theirs.txt")
	d := f.pushingDaemon()
	// Another worktree whose folder is away for now, as on an unplugged drive.
	away := filepath.Join(t.TempDir(), "away")
	git(t, f.repo, "worktree", "add", "-q", "--detach", away)
	if err := os.Rename(away, away+"-moved"); err != nil {
		t.Fatal(err)
	}
	// A hook that only works in the project's own folder.
	writeScript(t, filepath.Join(f.repo, ".git", "hooks", "post-checkout"), "#!/bin/sh\ntest -d .git\n")
	f.agentFinishes(d, "complete")
	tick(t, d)
	if fails := syncFailures(d); len(fails) != 0 {
		t.Fatalf("sync failures %v: %s", fails, syncError(d))
	}
	head := f.head()
	if f.originSHA("main") != head || f.originSHA("go-backend") != head || git(t, f.repo, "rev-parse", "HEAD~1") != theirs {
		t.Errorf("head %s, origin main %s go-backend %s", head, f.originSHA("main"), f.originSHA("go-backend"))
	}
	if files := git(t, f.repo, "ls-tree", "-r", "--name-only", "HEAD"); files != ".gitignore\nfeature.py\ntheirs.txt" {
		t.Errorf("committed %q", files)
	}
	// The work tree and index followed, and nothing is left behind.
	if s := git(t, f.repo, "status", "--porcelain"); s != "" {
		t.Errorf("tree not clean: %q", s)
	}
	if _, err := os.Stat(filepath.Join(f.repo, "theirs.txt")); err != nil {
		t.Error(err)
	}
	if list := git(t, f.repo, "worktree", "list", "--porcelain"); strings.Count(list, "worktree ") != 2 || !strings.Contains(list, "/away") {
		t.Errorf("want the project and the worktree that is away:\n%s", list)
	}
}

func TestCommitMadeDuringTheRebaseIsNeitherPublishedNorLost(t *testing.T) {
	f := newRemoteRepo(t)
	theirs := f.theirsOnOrigin(t, "theirs.txt")
	d := f.pushingDaemon()
	writeScript(t, filepath.Join(f.repo, ".git", "hooks", "pre-rebase"), f.sneak())
	f.agentFinishes(d, "complete")
	tick(t, d)
	f.unclaimedStaysHere(t)
	if f.originSHA("main") != theirs {
		t.Errorf("origin main %s, want %s", f.originSHA("main"), theirs)
	}
	if fails := syncFailures(d); len(fails) != 1 || fails[0] != "rebase" {
		t.Errorf("sync failures %v: %s", fails, syncError(d))
	}
	if s := git(t, f.repo, "status", "--porcelain"); s != "" {
		t.Errorf("tree not clean: %q", s)
	}
}

// Commits the agent made itself before releasing are part of the handoff.
func TestCommitsMadeBeforeTheReleaseArePublished(t *testing.T) {
	f := newRemoteRepo(t)
	d := f.pushingDaemon()
	os.WriteFile(filepath.Join(f.repo, "own.py"), []byte("own\n"), 0o644)
	git(t, f.repo, "add", ".")
	git(t, f.repo, "commit", "-q", "-m", "the agent's own")
	f.agentFinishes(d, "complete")
	tick(t, d)
	if fails := syncFailures(d); len(fails) != 0 || f.originSHA("main") != f.head() {
		t.Fatalf("sync failures %v: %s", fails, syncError(d))
	}
	if n := git(t, f.origin, "rev-list", "--count", "main"); n != "3" {
		t.Errorf("%s commits on origin, want 3", n)
	}
}

// Without auto_commit, work that isn't committed isn't silently left out of a push.
func TestUncommittedWorkStopsThePushWithoutAutoCommit(t *testing.T) {
	f := newRemoteRepo(t)
	d := f.pushingDaemon()
	d.Config.Git.AutoCommit = false
	os.WriteFile(filepath.Join(f.repo, ".gitignore"), []byte(".orchestra/\n*.log\n"), 0o644)
	f.agentFinishes(d, "complete")
	tick(t, d)
	if fails := syncFailures(d); len(fails) != 1 || fails[0] != "rebase" || len(eventsOf(d, model.GitSynced)) != 0 {
		t.Errorf("sync failures %v: %s", fails, syncError(d))
	}
}

// The project may be a subfolder of its repository.
func TestHandoffShipsFromASubfolderOfTheRepository(t *testing.T) {
	f := newRemoteRepo(t)
	git(t, f.repo, "rm", "-q", ".gitignore")
	os.MkdirAll(filepath.Join(f.repo, "sub"), 0o755)
	os.WriteFile(filepath.Join(f.repo, "sub", "a.txt"), []byte("a\n"), 0o644)
	git(t, f.repo, "add", ".")
	git(t, f.repo, "commit", "-q", "-m", "sub")
	git(t, f.repo, "push", "-q", "origin", "main", "main:go-backend")
	f.theirsOnOrigin(t, "theirs.txt") // so that the rebase runs too
	top := f.repo
	f.repo = filepath.Join(top, "sub")
	d := f.pushingDaemon()
	f.agentFinishes(d, "complete")
	tick(t, d)
	if got := skipReasons(d); len(got) != 0 {
		t.Fatalf("skipped: %v", got)
	}
	if fails := syncFailures(d); len(fails) != 0 {
		t.Fatalf("sync failures %v: %s", fails, syncError(d))
	}
	if files := git(t, top, "ls-tree", "-r", "--name-only", "HEAD"); files != "sub/a.txt\nsub/feature.py\ntheirs.txt" {
		t.Errorf("committed %q", files)
	}
}

// filter makes git run script when it reads (clean) or writes (smudge) a file by that name.
func (f *remoteFixture) filter(t *testing.T, name, kind, script string) {
	t.Helper()
	path := filepath.Join(t.TempDir(), kind)
	writeScript(t, path, "#!/bin/sh\n"+script+"exec cat\n")
	writeScript(t, filepath.Join(f.repo, ".git", "info", "attributes"), name+" filter=race\n")
	git(t, f.repo, "config", "filter.race."+kind, "'"+filepath.ToSlash(path)+"'")
}

// Someone commits the handed-off files themselves just before the daemon does. The daemon
// must not take that for "nothing to commit" and report work as published that wasn't.
func TestHandedOffFilesCommittedBySomeoneElseAreNotReportedAsPublished(t *testing.T) {
	f := newRemoteRepo(t)
	d := f.pushingDaemon()
	// Runs while the daemon stages: the snapshots before it use another index.
	f.filter(t, "feature.py", "clean", `if [ -z "$GIT_INDEX_FILE" ] && [ ! -e .git/raced ]; then
  : > .git/raced
  export GIT_INDEX_FILE="$PWD/.git/race-index"
  git add . < /dev/null
  c=$(git commit-tree -p HEAD -m unclaimed "$(git write-tree)") && git update-ref HEAD "$c"
fi
`)
	f.agentFinishes(d, "complete")
	tick(t, d)
	if _, err := os.Stat(filepath.Join(f.repo, ".git", "raced")); err != nil {
		t.Fatal("the other commit was not made")
	}
	if fails := syncFailures(d); len(fails) != 1 || fails[0] != "tree" || !strings.Contains(syncError(d), "HEAD moved") {
		t.Errorf("sync failures %v: %s", fails, syncError(d))
	}
	if n := len(eventsOf(d, model.GitSynced)); n != 0 {
		t.Errorf("reported as published, but origin main is %s", f.originSHA("main"))
	}
}

// Someone commits after the daemon looked at main, while it updates the files to the
// rebased commit. Their commit stays, and the update is taken back.
func TestCommitMadeWhileTheFilesAreUpdatedIsKept(t *testing.T) {
	f := newRemoteRepo(t)
	theirs := f.theirsOnOrigin(t, "theirs.txt")
	d := f.pushingDaemon()
	// Only in the project: in the temporary worktree .git is a file.
	f.filter(t, "theirs.txt", "smudge", `if [ -d .git ] && [ ! -e .git/raced ]; then
  : > .git/raced
  c=$(git commit-tree -p HEAD -m unclaimed 'HEAD^{tree}') && git update-ref HEAD "$c"
fi
`)
	f.agentFinishes(d, "complete")
	tick(t, d)
	if _, err := os.Stat(filepath.Join(f.repo, ".git", "raced")); err != nil {
		t.Fatal("the other commit was not made")
	}
	f.unclaimedStaysHere(t)
	if f.originSHA("main") != theirs {
		t.Errorf("origin main %s, want %s", f.originSHA("main"), theirs)
	}
	if fails := syncFailures(d); len(fails) != 1 || fails[0] != "rebase" {
		t.Errorf("sync failures %v: %s", fails, syncError(d))
	}
	if s := git(t, f.repo, "status", "--porcelain"); s != "" {
		t.Errorf("the remote's changes were left behind: %q", s)
	}
}

// Someone amends the daemon's commit: that is no longer the daemon's to undo.
func TestAnAmendedCommitIsNotUndone(t *testing.T) {
	f := newRepo(t)
	d := f.daemon("verify-lock-held")
	os.WriteFile(filepath.Join(f.repo, "a.txt"), []byte("a"), 0o644)
	git(t, f.repo, "add", ".")
	git(t, f.repo, "commit", "-q", "-m", "the daemon's")
	own := f.head()
	git(t, f.repo, "commit", "-q", "--amend", "-m", "amended")
	amended := f.head()
	if d.Git.UndoCommit(own, f.baseSHA) || f.head() != amended {
		t.Errorf("undid an amended commit: HEAD %s, want %s", f.head(), amended)
	}
}

// What git, a hook or the remote prints goes into the event log, which agents read.
func TestSyncFailureHidesCredentials(t *testing.T) {
	f := newRemoteRepo(t)
	d := f.pushingDaemon()
	writeScript(t, filepath.Join(f.origin, "hooks", "pre-receive"), "#!/bin/sh\necho 'see https://user:made-up-secret@example.invalid/x' >&2\nexit 1\n")
	f.agentFinishes(d, "complete")
	tick(t, d)
	if fails := syncFailures(d); len(fails) != 1 || fails[0] != "push" {
		t.Fatalf("sync failures %v: %s", fails, syncError(d))
	}
	if msg := syncError(d); strings.Contains(msg, "made-up-secret") || !strings.Contains(msg, "example.invalid") {
		t.Errorf("error %q", msg)
	}
}
