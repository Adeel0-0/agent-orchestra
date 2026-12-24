package gitsync

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

type routeFixture struct {
	t                 *testing.T
	repo, mine, other string
}

// newRouteFixture is a repository whose origin is mine.git, with one commit that is there
// and a newer one that is not.
func newRouteFixture(t *testing.T) *routeFixture {
	t.Helper()
	root := t.TempDir()
	f := &routeFixture{t, filepath.Join(root, "repo"), filepath.Join(root, "mine.git"), filepath.Join(root, "other.git")}
	git(t, root, "init", "-q", "-b", "main", f.repo)
	for _, bare := range []string{f.mine, f.other} {
		git(t, root, "init", "-q", "--bare", "-b", "main", bare)
	}
	f.git("config", "user.email", "t@example.com")
	f.git("config", "user.name", "t")
	f.git("commit", "-q", "--allow-empty", "-m", "one")
	f.git("remote", "add", "origin", f.mine)
	f.git("push", "-q", "origin", "main")
	f.git("commit", "-q", "--allow-empty", "-m", "two")
	return f
}

func (f *routeFixture) git(args ...string) string { f.t.Helper(); return git(f.t, f.repo, args...) }

func (f *routeFixture) route(e *Engine) Route {
	f.t.Helper()
	route, err := e.Route("origin")
	if err != nil {
		f.t.Fatal(err)
	}
	return route
}

// redirects are changes that lead origin somewhere else after its route was read.
var redirects = map[string]func(f *routeFixture) []string{
	"url":       func(f *routeFixture) []string { return []string{"remote", "set-url", "origin", f.other} },
	"insteadOf": func(f *routeFixture) []string { return []string{"config", "url." + f.other + ".insteadOf", f.mine} },
	"shorter prefix": func(f *routeFixture) []string {
		return []string{"config", "url." + strings.TrimSuffix(f.other, ".git") + ".insteadOf", strings.TrimSuffix(f.mine, ".git")}
	},
}

func TestAFetchGoesWhereTheRouteLed(t *testing.T) {
	changes := map[string]func(f *routeFixture) []string{
		"uploadpack":         func(*routeFixture) []string { return []string{"config", "remote.origin.uploadpack", "false"} },
		"the remote is gone": func(*routeFixture) []string { return []string{"remote", "remove", "origin"} },
	}
	for name, change := range redirects {
		changes[name] = change
	}
	for name, change := range changes {
		t.Run(name, func(t *testing.T) {
			f := newRouteFixture(t)
			e := New(f.repo)
			route := f.route(e)
			f.git(change(f)...)
			f.git("update-ref", "-d", "refs/remotes/origin/main")
			if !e.Fetch(route.FetchFrom("origin")) {
				t.Fatal(e.LastError)
			}
			// The usual refs are updated, and nothing of the temporary remote stays.
			if refs := f.git("for-each-ref", "--format=%(refname)"); refs != "refs/heads/main\nrefs/remotes/origin/main" {
				t.Errorf("refs after the fetch: %q", refs)
			}
			if data, _ := os.ReadFile(filepath.Join(f.repo, ".git", "config")); strings.Contains(string(data), "orchestra") {
				t.Errorf("the project's settings changed: %s", data)
			}
		})
	}
}

// Settings that Orchestra's own environment gives git stay in force beside the pin.
func TestAPinKeepsSettingsFromTheEnvironment(t *testing.T) {
	f := newRouteFixture(t)
	t.Setenv("GIT_CONFIG_COUNT", "1")
	t.Setenv("GIT_CONFIG_KEY_0", "url."+f.mine+".insteadOf")
	t.Setenv("GIT_CONFIG_VALUE_0", "from-the-environment:")
	f.git("remote", "set-url", "origin", "from-the-environment:")
	e := New(f.repo)
	pin := f.route(e).FetchFrom("origin")
	if pin.Env["GIT_CONFIG_KEY_0"] != "" || pin.Env["GIT_CONFIG_KEY_1"] == "" {
		t.Errorf("the pin replaces settings: %v", pin.Env)
	}
	if !e.Fetch(pin) {
		t.Fatal(e.LastError)
	}
}

// Without anything to pin, git gets the remote's name: no route, or a remote in a file of
// the old kind, of which the settings know nothing.
func TestAFetchByNameWithoutAPin(t *testing.T) {
	if pin := (Route{}).FetchFrom("origin"); pin.Remote != "origin" || len(pin.Env) != 0 {
		t.Errorf("pin %+v", pin)
	}
	f := newRouteFixture(t)
	f.git("remote", "remove", "origin")
	dir := filepath.Join(f.repo, ".git", "remotes")
	os.MkdirAll(dir, 0o755)
	os.WriteFile(filepath.Join(dir, "origin"), []byte("URL: "+f.mine+"\nPull: refs/heads/main:refs/remotes/origin/main\n"), 0o644)
	e := New(f.repo)
	route, err := e.Route("origin")
	if err != nil {
		t.Skipf("this git no longer reads such files: %v", err)
	}
	if pin := route.FetchFrom("origin"); pin.Remote != "origin" {
		t.Errorf("pin %+v", pin)
	}
}

// Git itself refuses a push that would go anywhere but where the route led.
func TestAPushGoesNowhereElse(t *testing.T) {
	changes := map[string]func(f *routeFixture) []string{
		"pushurl":       func(f *routeFixture) []string { return []string{"config", "remote.origin.pushurl", f.other} },
		"pushInsteadOf": func(f *routeFixture) []string { return []string{"config", "url." + f.other + ".pushInsteadOf", f.mine} },
	}
	for name, change := range redirects {
		changes[name] = change
	}
	for name, change := range changes {
		t.Run(name, func(t *testing.T) {
			f := newRouteFixture(t)
			e := New(f.repo)
			route, before := f.route(e), git(t, f.mine, "rev-parse", "main")
			f.git(change(f)...)
			if e.FastForwardBranch("main", "main", "origin", route) || !strings.Contains(e.LastError, "changed after it was checked") {
				t.Errorf("the push went on: %q", e.LastError)
			}
			if refs := git(t, f.other, "for-each-ref"); refs != "" || git(t, f.mine, "rev-parse", "main") != before {
				t.Errorf("something was pushed: %q", refs)
			}
		})
	}
}

// With nothing changed, a guarded push is the usual push: every address, the project's own
// settings and rewriting rules, and its hooks, which see the remote's own name.
func TestAGuardedPushIsTheUsualPush(t *testing.T) {
	f := newRouteFixture(t)
	marks := filepath.Join(f.repo, ".git")
	f.git("config", "url."+filepath.Dir(f.mine)+string(filepath.Separator)+".insteadOf", "short:")
	f.git("config", "--add", "remote.origin.pushurl", "short:mine.git")
	f.git("config", "--add", "remote.origin.pushurl", "short:other.git")
	for name, script := range map[string]string{
		"pre-push":              "echo \"$1 $(cut -d' ' -f3)\" >> .git/pushed\n",
		"reference-transaction": "echo \"$1\" >> .git/noted\n",
	} {
		if err := os.WriteFile(filepath.Join(marks, "hooks", name), []byte("#!/bin/sh\n"+script), 0o755); err != nil {
			t.Fatal(err)
		}
	}
	e := New(f.repo)
	if !e.FastForwardBranch("main", "main", "origin", f.route(e)) {
		t.Fatal(e.LastError)
	}
	want := f.git("rev-parse", "main")
	if git(t, f.mine, "rev-parse", "main") != want || git(t, f.other, "rev-parse", "main") != want {
		t.Error("not every push address received the commit")
	}
	if f.git("rev-parse", "origin/main") != want {
		t.Error("origin/main did not follow")
	}
	if data, _ := os.ReadFile(filepath.Join(marks, "pushed")); string(data) != "origin refs/heads/main\norigin refs/heads/main\n" {
		t.Errorf("the project's pre-push hook saw %q", data)
	}
	if data, _ := os.ReadFile(filepath.Join(marks, "noted")); !strings.Contains(string(data), "committed") {
		t.Errorf("the project's reference-transaction hook saw %q", data)
	}
	if left, _ := filepath.Glob(filepath.Join(marks, "orchestra-push-*")); len(left) != 0 {
		t.Errorf("left behind: %v", left)
	}

	// Its hook can still stop the push.
	os.WriteFile(filepath.Join(marks, "hooks", "pre-push"), []byte("#!/bin/sh\n[ \"$1\" != origin ]\n"), 0o755)
	f.git("commit", "-q", "--allow-empty", "-m", "three")
	if e.FastForwardBranch("main", "main", "origin", f.route(e)) {
		t.Error("the project's hook protects origin, but the push went on")
	}
}

// Git LFS compares with what is on the remote by its name: a push of old commits to a new
// branch must not need old files that are only on the server.
func TestAGuardedPushWorksWithGitLFS(t *testing.T) {
	if exec.Command("git", "lfs", "version").Run() != nil {
		t.Skip("git-lfs is not installed")
	}
	f := newRouteFixture(t)
	f.git("lfs", "install", "--local")
	os.WriteFile(filepath.Join(f.repo, ".gitattributes"), []byte("*.bin filter=lfs diff=lfs merge=lfs -text\n"), 0o644)
	os.WriteFile(filepath.Join(f.repo, "a.bin"), []byte("large"), 0o644)
	f.git("add", ".")
	f.git("commit", "-q", "-m", "large file")
	f.git("push", "-q", "origin", "main")
	if err := os.RemoveAll(filepath.Join(f.repo, ".git", "lfs", "objects")); err != nil {
		t.Fatal(err)
	}
	e := New(f.repo)
	if !e.FastForwardBranch("new", "main", "origin", f.route(e)) {
		t.Fatal(e.LastError)
	}
}

// The project's hook may push somewhere else itself, or run tests that do.
func TestTheGuardDoesNotFollowTheProjectsHook(t *testing.T) {
	f := newRouteFixture(t)
	hook := "#!/bin/sh\n[ -z \"$BACKUP\" ] || exit 0\nexport BACKUP=1\n" +
		"git rev-parse --git-path hooks > .git/hooks-path\nenv | grep ^ORCHESTRA_ > .git/left\ngit push -q '" + filepath.ToSlash(f.other) + "' main\n"
	if err := os.WriteFile(filepath.Join(f.repo, ".git", "hooks", "pre-push"), []byte(hook), 0o755); err != nil {
		t.Fatal(err)
	}
	e := New(f.repo)
	if !e.FastForwardBranch("main", "main", "origin", f.route(e)) {
		t.Fatal(e.LastError)
	}
	if want := f.git("rev-parse", "main"); git(t, f.mine, "rev-parse", "main") != want || git(t, f.other, "rev-parse", "main") != want {
		t.Error("the push or the hook's own backup is missing")
	}
	if data, _ := os.ReadFile(filepath.Join(f.repo, ".git", "hooks-path")); strings.TrimSpace(string(data)) != ".git/hooks" {
		t.Errorf("the hook sees its folder as %q", data)
	}
	if data, _ := os.ReadFile(filepath.Join(f.repo, ".git", "left")); len(data) != 0 {
		t.Errorf("the hook sees the guard's variables: %q", data)
	}
}

// The address can stay the same while git runs another program there.
func TestAPushRunsTheProgramThatWasChecked(t *testing.T) {
	other := func(f *routeFixture) string {
		return "sh -c 'exec git-receive-pack \"" + filepath.ToSlash(f.other) + "\"' x"
	}
	f := newRouteFixture(t)
	e := New(f.repo)
	route := f.route(e)
	f.git("config", "remote.origin.receivepack", other(f))
	if !e.FastForwardBranch("main", "main", "origin", route) {
		t.Fatal(e.LastError)
	}
	if refs := git(t, f.other, "for-each-ref"); refs != "" || git(t, f.mine, "rev-parse", "main") != f.git("rev-parse", "main") {
		t.Errorf("the other repository received %q", refs)
	}
	// One that was there when the route was read is used.
	f = newRouteFixture(t)
	e = New(f.repo)
	f.git("push", "-q", f.other, "main~1:refs/heads/main") // git takes its commits for known
	f.git("config", "remote.origin.receivepack", other(f))
	if !e.FastForwardBranch("new", "main", "origin", f.route(e)) {
		t.Fatal(e.LastError)
	}
	if refs := git(t, f.other, "for-each-ref", "--format=%(refname)"); refs != "refs/heads/main\nrefs/heads/new" {
		t.Errorf("the configured program was not used: %q", refs)
	}
}

func TestAPushGuardNeedsACheckedAddress(t *testing.T) {
	if _, err := NewPushGuard(t.TempDir(), "", Route{}); err == nil {
		t.Error("a guard without an address")
	}
	if _, err := NewPushGuard("", "", Route{pushTo: []string{"x"}}); err == nil {
		t.Error("a guard outside a repository")
	}
}
