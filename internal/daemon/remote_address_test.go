package daemon

import (
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"

	"github.com/Adeel0-0/agent-orchestra/internal/model"
)

// Any agent can change where a remote points: worktrees share the project's Git
// settings, so a session elsewhere is enough. The daemon must not fetch from, rebase
// onto or push to an address that changed after it started.

func (f *remoteFixture) otherOrigin() string {
	f.t.Helper()
	other := strings.TrimSuffix(f.origin, "origin.git") + "other.git"
	git(f.t, f.repo, "clone", "-q", "--bare", f.origin, other)
	return other
}

func syncError(d *Daemon) string {
	for _, e := range eventsOf(d, model.GitSyncFailed) {
		return e.Payload["error"].(string)
	}
	return ""
}

func TestHandoffIsNotPublishedToAnAddressChangedWhileTheDaemonRuns(t *testing.T) {
	for name, c := range map[string]struct {
		git   []string // OTHER and ORIGIN stand for the two addresses
		names string   // the setting that the failure names; "" if it names both addresses
	}{
		"url":       {[]string{"remote", "set-url", "origin", "OTHER"}, ""},
		"pushurl":   {[]string{"config", "remote.origin.pushurl", "OTHER"}, ""},
		"insteadOf": {[]string{"config", "url.OTHER.insteadOf", "ORIGIN"}, ""},
		// The address stays the same, but git runs this instead of the real receive-pack.
		"receivepack": {[]string{"config", "remote.origin.receivepack", "OTHER"}, "remote.origin.receivepack"},
		// git leaves the branch out and reports success.
		"recurseSubmodules": {[]string{"config", "push.recurseSubmodules", "only"}, "push.recursesubmodules"},
	} {
		t.Run(name, func(t *testing.T) {
			f := newRemoteRepo(t)
			other := f.otherOrigin()
			d := f.pushingDaemon()
			startInBackground(t, d)
			args := strings.Join(c.git, "\x00")
			args = strings.NewReplacer("OTHER", other, "ORIGIN", f.origin).Replace(args)
			git(t, f.repo, strings.Split(args, "\x00")...)
			f.agentFinishes(d, "complete")
			waitFor(t, "the handoff to be refused", func() bool { return len(syncFailures(d)) > 0 })

			if fails := syncFailures(d); len(fails) != 1 || fails[0] != "remote" {
				t.Fatalf("sync failures %v: %s", fails, syncError(d))
			}
			msg := syncError(d)
			if c.names != "" {
				if !strings.Contains(msg, c.names) {
					t.Errorf("the failure does not name the setting: %q", msg)
				}
			} else if !strings.Contains(msg, other) || !strings.Contains(msg, f.origin) {
				t.Errorf("the failure does not name both addresses: %q", msg)
			}
			nothingPublished(t, f, d)
			if sha := git(t, other, "rev-parse", "main"); sha != f.baseSHA {
				t.Errorf("the other repository received %s", sha)
			}
		})
	}
}

// Taking commits from somewhere else and pushing them to the right place is as bad.
func TestHandoffIsNotRebasedOntoAnAddressChangedWhileTheDaemonRuns(t *testing.T) {
	f := newRemoteRepo(t)
	other := f.otherOrigin()
	git(t, f.repo, "config", "remote.origin.pushurl", f.origin)
	d := f.pushingDaemon()
	startInBackground(t, d)
	git(t, f.repo, "config", "remote.origin.url", other) // pushes still go to origin
	f.agentFinishes(d, "complete")
	waitFor(t, "the handoff to be refused", func() bool { return len(syncFailures(d)) > 0 })
	if fails := syncFailures(d); len(fails) != 1 || fails[0] != "remote" {
		t.Fatalf("sync failures %v: %s", fails, syncError(d))
	}
	nothingPublished(t, f, d)
}

// Committing runs hooks and takes time, so the address is checked again before the push.
func TestAnAddressChangedDuringTheCommitIsCaughtBeforeThePush(t *testing.T) {
	f := newRemoteRepo(t)
	other := f.otherOrigin()
	d := f.pushingDaemon()
	startInBackground(t, d)
	hook := "#!/bin/sh\ngit config remote.origin.pushurl '" + filepath.ToSlash(other) + "'\n"
	if err := os.WriteFile(filepath.Join(f.repo, ".git", "hooks", "pre-commit"), []byte(hook), 0o755); err != nil {
		t.Fatal(err)
	}
	f.agentFinishes(d, "complete")
	waitFor(t, "the push to be refused", func() bool { return len(syncFailures(d)) > 0 })
	if fails := syncFailures(d); len(fails) != 1 || fails[0] != "remote" {
		t.Fatalf("sync failures %v: %s", fails, syncError(d))
	}
	if n := len(eventsOf(d, model.GitCommitted)); n != 1 {
		t.Errorf("%d commits reported; the change must come after the first check", n)
	}
	if git(t, other, "rev-parse", "main") != f.baseSHA || f.originSHA("main") != f.baseSHA {
		t.Error("something was pushed")
	}
}

// The sync branches are pushed one after the other: each time the address is checked first.
func TestAnAddressChangedAfterTheFirstPushStopsTheSyncBranches(t *testing.T) {
	f := newRemoteRepo(t)
	other := f.otherOrigin()
	d := f.pushingDaemon()
	startInBackground(t, d)
	hook := "#!/bin/sh\nunset GIT_DIR\ngit -C '" + filepath.ToSlash(f.repo) + "' config remote.origin.pushurl '" + filepath.ToSlash(other) + "'\n"
	if err := os.WriteFile(filepath.Join(f.origin, "hooks", "post-receive"), []byte(hook), 0o755); err != nil {
		t.Fatal(err)
	}
	f.agentFinishes(d, "complete")
	waitFor(t, "the sync to be stopped", func() bool { return len(syncFailures(d)) > 0 || len(eventsOf(d, model.GitSynced)) > 0 })
	if fails := syncFailures(d); len(fails) != 1 || fails[0] != "remote" {
		t.Fatalf("sync failures %v: %s", fails, syncError(d))
	}
	if f.originSHA("main") == f.baseSHA {
		t.Error("the change did not come after the first push")
	}
	if sha := git(t, other, "rev-parse", "go-backend"); sha != f.baseSHA {
		t.Errorf("the other repository received %s", sha)
	}
}

func TestRestartingTheDaemonAcceptsTheNewAddress(t *testing.T) {
	f := newRemoteRepo(t)
	other := f.otherOrigin()
	first := f.pushingDaemon()
	_, stop := startInBackground(t, first)
	git(t, f.repo, "remote", "set-url", "origin", other)
	stop()

	second := f.pushingDaemon()
	startInBackground(t, second)
	f.agentFinishes(second, "complete")
	waitFor(t, "the handoff to be published", func() bool { return len(eventsOf(second, model.GitSynced)) > 0 })
	if sha := git(t, other, "rev-parse", "main"); sha != f.head() || sha == f.baseSHA {
		t.Errorf("the new address holds %s, want %s", sha, f.head())
	}
}

// Without pushing, the remote is not used and may change freely.
func TestAChangedAddressDoesNotMatterWithoutPushing(t *testing.T) {
	f := newRemoteRepo(t)
	d := f.pushingDaemon()
	d.Config.Git.AutoPush = false
	startInBackground(t, d)
	git(t, f.repo, "remote", "set-url", "origin", f.otherOrigin())
	f.agentFinishes(d, "complete")
	waitFor(t, "the handoff to be committed", func() bool { return len(eventsOf(d, model.GitSynced)) > 0 })
	if fails := syncFailures(d); len(fails) != 0 {
		t.Errorf("sync failures %v", fails)
	}
}

// raceGit puts a git first on PATH that, just before the first command named verb runs,
// points origin at to (with change, "remote set-url origin" if not given). That is after the
// daemon's last look at the address.
func (f *remoteFixture) raceGit(verb, to string, change ...string) {
	f.t.Helper()
	if runtime.GOOS == "windows" {
		f.t.Skip("the made-up git is a shell script")
	}
	real, err := exec.LookPath("git")
	if err != nil {
		f.t.Fatal(err)
	}
	set := "remote set-url origin"
	if len(change) > 0 {
		set = change[0]
	}
	bin := f.t.TempDir()
	script := "#!/bin/sh\nfor a in \"$@\"; do\n  if [ \"$a\" = " + verb + " ] && [ ! -e '" + bin + "/raced' ]; then\n    : > '" + bin + "/raced'\n" +
		"    '" + real + "' -C '" + f.repo + "' " + set + " '" + to + "'\n  fi\ndone\nexec '" + real + "' \"$@\"\n"
	if err := os.WriteFile(filepath.Join(bin, "git"), []byte(script), 0o755); err != nil {
		f.t.Fatal(err)
	}
	f.t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))
	f.t.Cleanup(func() {
		if _, err := os.Stat(filepath.Join(bin, "raced")); err != nil {
			f.t.Errorf("git %s never ran", verb)
		}
	})
}

// Git reads the settings again when it pushes, and then refuses any other address.
func TestAnAddressChangedAfterTheLastCheckGetsNothing(t *testing.T) {
	f := newRemoteRepo(t)
	other := f.otherOrigin()
	d := f.pushingDaemon()
	d.lookAtRemote()
	f.raceGit("push", other)
	f.agentFinishes(d, "complete")
	tick(t, d)
	if sha := git(t, other, "rev-parse", "main"); sha != f.baseSHA {
		t.Errorf("the other repository received %s", sha)
	}
	if f.originSHA("main") != f.baseSHA {
		t.Errorf("origin main %s, want %s", f.originSHA("main"), f.baseSHA)
	}
	// The failure names the change, not just a push that failed.
	if fails := syncFailures(d); len(fails) != 1 || fails[0] != "remote" {
		t.Errorf("sync failures %v: %s", fails, syncError(d))
	}
}

// Commits from an address that changed must not end up under the local main either: a later
// sync would push them to the right one.
func TestCommitsFromAChangedAddressAreNotTaken(t *testing.T) {
	for name, race := range map[string]func(f *remoteFixture, other string){
		"during the commit": func(f *remoteFixture, other string) {
			writeScript(f.t, filepath.Join(f.repo, ".git", "hooks", "pre-commit"),
				"#!/bin/sh\ngit config remote.origin.url '"+filepath.ToSlash(other)+"'\n")
		},
		"just before the fetch": func(f *remoteFixture, other string) { f.raceGit("fetch", other) },
	} {
		t.Run(name, func(t *testing.T) {
			f := newRemoteRepo(t)
			other := f.otherOrigin()
			clone := filepath.Join(t.TempDir(), "clone")
			git(t, f.repo, "clone", "-q", other, clone)
			git(t, clone, "-c", "user.name=x", "-c", "user.email=x@example.com", "commit", "-q", "--allow-empty", "-m", "not ours")
			git(t, clone, "push", "-q", "origin", "main")
			d := f.pushingDaemon()
			d.lookAtRemote()
			race(f, other)
			f.agentFinishes(d, "complete")
			tick(t, d)
			if log := git(t, f.repo, "log", "--format=%s", "--all"); strings.Contains(log, "not ours") {
				t.Errorf("commits from the other address were taken:\n%s", log)
			}
			if fails := syncFailures(d); len(fails) != 1 || fails[0] != "remote" {
				t.Errorf("sync failures %v: %s", fails, syncError(d))
			}
			if f.originSHA("main") != f.baseSHA {
				t.Error("something was pushed")
			}
		})
	}
}

// Someone changes the address and fetches from it right after the daemon's own fetch, which
// moves the branch that the daemon is about to put main on.
func TestABranchFetchedFromAChangedAddressIsNotRebasedOnto(t *testing.T) {
	f := newRemoteRepo(t)
	other := f.otherOrigin()
	clone := filepath.Join(t.TempDir(), "clone")
	git(t, f.repo, "clone", "-q", other, clone)
	git(t, clone, "-c", "user.name=x", "-c", "user.email=x@example.com", "commit", "-q", "--allow-empty", "-m", "not ours")
	git(t, clone, "push", "-q", "origin", "main")
	f.theirsOnOrigin(t, "theirs.txt") // so that the daemon's fetch moves the branch
	d := f.pushingDaemon()
	d.lookAtRemote()
	writeScript(t, filepath.Join(f.repo, ".git", "hooks", "reference-transaction"), "#!/bin/sh\n"+
		"[ \"$1\" = committed ] && [ ! -e .git/raced ] && grep -q refs/remotes/origin/main || exit 0\n: > .git/raced\n"+
		"git remote set-url origin '"+filepath.ToSlash(other)+"' && git fetch -q origin\n")
	f.agentFinishes(d, "complete")
	tick(t, d)
	if log := git(t, f.repo, "log", "--format=%s", "origin/main"); !strings.Contains(log, "not ours") {
		t.Fatalf("the other fetch did not happen:\n%s", log)
	}
	if log := git(t, f.repo, "log", "--format=%s", "main"); strings.Contains(log, "not ours") {
		t.Errorf("main was put on top of commits from the other address:\n%s", log)
	}
	if fails := syncFailures(d); len(fails) != 1 || fails[0] != "remote" {
		t.Errorf("sync failures %v: %s", fails, syncError(d))
	}
}

// The daemon began without a remote, which leaves nothing to compare with. One that is there
// just for the fetch must not decide what main is put on.
func TestARemoteThatComesAndGoesIsNotTrusted(t *testing.T) {
	f := newRemoteRepo(t)
	git(t, f.repo, "remote", "remove", "origin")
	d := f.pushingDaemon()
	d.lookAtRemote()
	f.raceGit("fetch", f.origin, "remote add origin")
	writeScript(t, filepath.Join(f.repo, ".git", "hooks", "reference-transaction"),
		"#!/bin/sh\n[ \"$1\" = committed ] && grep -q refs/remotes/origin/main && git config --remove-section remote.origin\nexit 0\n")
	f.agentFinishes(d, "complete")
	tick(t, d)
	if fails := syncFailures(d); len(fails) != 1 || fails[0] != "remote" || !strings.Contains(syncError(d), "came and went") {
		t.Errorf("sync failures %v: %s", fails, syncError(d))
	}
}
