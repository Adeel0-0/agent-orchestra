package gitsync

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// pinFixture is a repository whose origin is mine.git, with one commit that is there and a
// newer one that is not.
func pinFixture(t *testing.T) (repo, mine, other string, git func(dir string, args ...string) string) {
	t.Helper()
	git = func(dir string, args ...string) string { t.Helper(); return gitIn(t, dir, args...) }
	root := t.TempDir()
	repo, mine, other = filepath.Join(root, "repo"), filepath.Join(root, "mine.git"), filepath.Join(root, "other.git")
	git(root, "init", "-q", "-b", "main", repo)
	git(root, "init", "-q", "--bare", "-b", "main", mine)
	git(root, "init", "-q", "--bare", "-b", "main", other)
	git(repo, "config", "user.email", "t@example.com")
	git(repo, "config", "user.name", "t")
	git(repo, "commit", "-q", "--allow-empty", "-m", "one")
	git(repo, "remote", "add", "origin", mine)
	git(repo, "push", "-q", "origin", "main")
	git(repo, "commit", "-q", "--allow-empty", "-m", "two")
	return repo, mine, other, git
}

func gitIn(t *testing.T, dir string, args ...string) string { t.Helper(); return git(t, dir, args...) }

// Whatever changes after the route was read, the push and the fetch go where it leads.
func TestAPinnedRemoteIsNotRedirected(t *testing.T) {
	for name, change := range map[string]func(mine, other string) []string{
		"url":                func(_, other string) []string { return []string{"remote", "set-url", "origin", other} },
		"pushurl":            func(_, other string) []string { return []string{"config", "remote.origin.pushurl", other} },
		"insteadOf":          func(mine, other string) []string { return []string{"config", "url." + other + ".insteadOf", mine} },
		"pushInsteadOf":      func(mine, other string) []string { return []string{"config", "url." + other + ".pushInsteadOf", mine} },
		"any address":        func(_, other string) []string { return []string{"config", "url." + other + ".insteadOf", ""} },
		"receivepack":        func(_, _ string) []string { return []string{"config", "remote.origin.receivepack", "false"} },
		"uploadpack":         func(_, _ string) []string { return []string{"config", "remote.origin.uploadpack", "false"} },
		"the remote is gone": func(_, _ string) []string { return []string{"remote", "remove", "origin"} },
	} {
		t.Run(name, func(t *testing.T) {
			repo, mine, other, git := pinFixture(t)
			e := New(repo)
			route, err := e.Route("origin")
			if err != nil {
				t.Fatal(err)
			}
			git(repo, change(mine, other)...)
			if !e.FastForwardBranch("main", "main", route.Pin()) {
				t.Fatal(e.LastError)
			}
			if got, want := git(mine, "rev-parse", "main"), git(repo, "rev-parse", "main"); got != want {
				t.Errorf("the checked address has %s, want %s", got, want)
			}
			if refs := git(other, "for-each-ref"); refs != "" {
				t.Errorf("the other address received %s", refs)
			}
			git(repo, "update-ref", "-d", "refs/remotes/origin/main")
			if !e.Fetch(route.Pin()) {
				t.Fatal(e.LastError)
			}
			// The usual refs are updated, and nothing of the temporary remote stays.
			if refs := git(repo, "for-each-ref", "--format=%(refname)"); refs != "refs/heads/main\nrefs/remotes/origin/main" {
				t.Errorf("refs after the fetch: %q", refs)
			}
			if data, _ := os.ReadFile(filepath.Join(repo, ".git", "config")); strings.Contains(string(data), "orchestra") {
				t.Errorf("the project's settings changed: %s", data)
			}
		})
	}
}

// The remote's own settings, several addresses and rewriting rules work as without a pin.
func TestAPinnedRemoteKeepsItsSettings(t *testing.T) {
	repo, mine, other, git := pinFixture(t)
	marker := filepath.Join(t.TempDir(), "ran")
	script := filepath.Join(t.TempDir(), "rp.sh")
	os.WriteFile(script, []byte("#!/bin/sh\n: > '"+filepath.ToSlash(marker)+"'\nexec git-receive-pack \"$@\"\n"), 0o755)
	git(repo, "config", "remote.origin.receivepack", "sh '"+filepath.ToSlash(script)+"'")
	git(repo, "config", "url."+filepath.Dir(mine)+string(filepath.Separator)+".insteadOf", "short:")
	git(repo, "config", "--add", "remote.origin.pushurl", "short:mine.git")
	git(repo, "config", "--add", "remote.origin.pushurl", "short:other.git")
	e := New(repo)
	route, err := e.Route("origin")
	if err != nil {
		t.Fatal(err)
	}
	if !e.FastForwardBranch("main", "main", route.Pin()) {
		t.Fatal(e.LastError)
	}
	want := git(repo, "rev-parse", "main")
	if git(mine, "rev-parse", "main") != want || git(other, "rev-parse", "main") != want {
		t.Error("not every push address received the commit")
	}
	if _, err := os.Stat(marker); err != nil {
		t.Error("remote.origin.receivepack was not used")
	}
}

// Settings that Orchestra's own environment gives git stay in force beside the pin.
func TestAPinKeepsSettingsFromTheEnvironment(t *testing.T) {
	repo, mine, _, git := pinFixture(t)
	t.Setenv("GIT_CONFIG_COUNT", "1")
	t.Setenv("GIT_CONFIG_KEY_0", "url."+mine+".insteadOf")
	t.Setenv("GIT_CONFIG_VALUE_0", "from-the-environment:")
	git(repo, "remote", "set-url", "origin", "from-the-environment:")
	e := New(repo)
	route, err := e.Route("origin")
	if err != nil {
		t.Fatal(err)
	}
	pin := route.Pin()
	if pin.Env["GIT_CONFIG_KEY_0"] != "" || pin.Env["GIT_CONFIG_KEY_1"] == "" {
		t.Errorf("the pin replaces settings: %v", pin.Env)
	}
	if !e.FastForwardBranch("main", "main", pin) {
		t.Fatal(e.LastError)
	}
}

// Without a route there is nothing to pin: git gets the remote's name.
func TestNoPinWithoutARoute(t *testing.T) {
	if pin := (Route{}).Pin(); pin.Remote != "" || len(pin.Env) != 0 {
		t.Errorf("pin %+v", pin)
	}
}
