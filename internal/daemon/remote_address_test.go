package daemon

import (
	"os"
	"path/filepath"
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
