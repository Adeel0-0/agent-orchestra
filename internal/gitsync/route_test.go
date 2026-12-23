package gitsync

import (
	"errors"
	"os/exec"
	"regexp"
	"strings"
	"testing"
)

// hiddenPart is what a shown address ends in when something was left out of it.
var hiddenPart = regexp.MustCompile(` \(part hidden, see git remote -v: [0-9a-f]{16}\)$`)

func TestAnAddressIsShownWithItsServerOrNotAtAll(t *testing.T) {
	long := strings.Repeat("a", 101)
	seen := map[string]string{}
	for address, want := range map[string]string{ // a "+" at the end: something is hidden
		"https://github.com/me/x.git":                "https://github.com/me/x.git",
		"https://github.com":                         "https://github.com",
		"https://host.invalid:8443/x":                "https://host.invalid:8443/x",
		"https://[::1]:8443/x.git":                   "https://[::1]:8443/x.git",
		"https://token@github.com/me/x.git":          "https://github.com/me/x.git",
		"https://me:secret@github.com/me/x.git":      "https://github.com/me/x.git",
		"https://me:secret2@github.com/me/x.git":     "https://github.com/me/x.git",
		"https://me:se@cret@github.com/me/x.git":     "https://github.com/me/x.git",
		"https://me%40x.invalid:secret@h.invalid/x":  "https://h.invalid/x",
		"HTTPS://me:secret@github.com/me/x.git":      "HTTPS://github.com/me/x.git",
		"https://github.com@evil.invalid/me/x.git":   "https://evil.invalid/me/x.git",
		"https://host.invalid/x.git?token=secret":    "https://host.invalid/x.git?...+",
		"ssh://git@host.invalid/~/x.git":             "ssh://git@host.invalid/~/x.git",
		"ssh://git@host.invalid:29418/x.git":         "ssh://git@host.invalid:29418/x.git",
		"ssh://git:secret@host.invalid/x.git":        "ssh://git@host.invalid/x.git+",
		"git@github.com:me/x.git":                    "git@github.com:me/x.git",
		"github.com:me/x.git":                        "github.com:me/x.git",
		`C:\Users\me\C#\x.git`:                       `C:\Users\me\C#\x.git`,
		"file:///D:/C#/x.git":                        "file:///D:/C#/x.git",
		"/srv/a@b#c:d/x.git":                         "/srv/a@b#c:d/x.git",
		"../x.git":                                   "../x.git",
		"//server/share/x.git":                       "//server/share/x.git",
		"":                                           "",
		"http://evil.invalid:1#@trusted.invalid/x":   "an unusual http address+",
		"http://evil.invalid:1?@trusted.invalid/x":   "an unusual http address+",
		`http://evil.invalid\@trusted.invalid/x`:     "an unusual http address+",
		"http://evil%2einvalid/x":                    "an unusual http address+",
		"https://me:se/cret@github.com/x":            "an unusual https address+",
		"ssh://trusted.invalid#@evil.invalid/x":      "an unusual ssh address+",
		"ssh://trusted.invalid#@evil2.invalid/x":     "an unusual ssh address+",
		"ssh://trusted.invalid?@evil.invalid/x":      "an unusual ssh address+",
		"ssh://evil.invalid%2F@trusted.invalid/x":    "an unusual ssh address+",
		"ssh://evil.invalid:1%2F@trusted.invalid/x":  "an unusual ssh address+",
		"ssh://git:secret@trusted.invalid@h.invalid": "an unusual ssh address+",
		"ssh://" + long + "@h.invalid/x":             "an unusual ssh address+",
		"https://" + long + ".invalid/x":             "an unusual https address+",
		"trusted.invalid#@evil.invalid:x":            "an unusual ssh address+",
		"a b@evil.invalid:x":                         "an unusual ssh address+",
		"oauth2:secret@gitlab.invalid/o/x.git":       "an unusual ssh address+",
		"https:/me:secret@h.invalid/x":               "an unusual ssh address+",
		"evil.invalid:git@github.com:me/x":           "an unusual ssh address+",
		`D:\work@home\x.git`:                         `D:\work@home\x.git`,
		" https://github.com/me/x.git":               "an unusual ssh address+",
		"ext::sh -c 'secret' %S x":                   "an unusual ext address+",
	} {
		clean := CleanAddress(address)
		got := shown(clean)
		text, hidden := strings.CutSuffix(want, "+")
		if other, taken := seen[clean]; taken && hidden {
			t.Errorf("%q and %q cannot be told apart", address, other)
		}
		seen[clean] = address
		if hidden != hiddenPart.MatchString(got) || hiddenPart.ReplaceAllString(got, "") != text {
			t.Errorf("%q is shown as %q, want %q", address, got, want)
		}
		if strings.Contains(got, "secret") {
			t.Errorf("%q is shown with its password: %q", address, got)
		}
	}
	// The same place with another user or token is no other place.
	if a, b := CleanAddress("https://me:one@github.com/me/x.git"), CleanAddress("https://github.com/me/x.git"); a != b {
		t.Errorf("a token makes another address: %q, %q", a, b)
	}
	if got := cleanAddresses(" https://one.invalid/x \n"); got == "https://one.invalid/x" {
		t.Error("spaces around an address are forgotten")
	}
	if got := shown("https://one.invalid/x "); got != `"https://one.invalid/x "` {
		t.Errorf("a space at the end cannot be seen: %s", got)
	}
	if got := cleanAddresses("https://one.invalid/x\r\nhttps://two.invalid/x\n"); got != "https://one.invalid/x\nhttps://two.invalid/x" {
		t.Errorf("two addresses: %q", got)
	}
}

func TestShownSpellsOutWhatMisleads(t *testing.T) {
	for in, want := range map[string]string{
		"https://a.invalid/x":                "https://a.invalid/x",
		"one\ntwo":                           `one\u000atwo`,
		"https://a.invalid/\u202egit.x":      `https://a.invalid/\u202egit.x`, // reverses the text after it
		"https://a.invalid/g\u0456t":         `https://a.invalid/g\u0456t`,    // a Cyrillic i
		"https://a.invalid/\u200b\x1b[2Jx":   `https://a.invalid/\u200b\u001b[2Jx`,
		"https://a.invalid/" + "\xff" + "/x": `https://a.invalid/\ufffd/x`,
	} {
		if got := shown(in); got != want {
			t.Errorf("shown(%q) = %q, want %q", in, got, want)
		}
	}
	// However long the rest is, the server is there.
	server := "ssh://" + strings.Repeat("u", 64) + "@" + strings.Repeat("h", 92) + ".invalid:65535/"
	long := shown(CleanAddress(server + strings.Repeat("a", 5000) + "/end"))
	if len(long) > maxShown+10 || !strings.HasPrefix(long, server) || !strings.HasSuffix(long, "/end") {
		t.Errorf("a long address is shown as %q", long)
	}
	// What is new comes first, so that it cannot hide at the end of a long list.
	many := strings.Repeat("https://known.invalid/x\n", maxListed+3)
	now, was := Route{Push: many + "https://new.invalid/x"}, Route{Push: strings.TrimSuffix(many, "\n")}
	if got := now.Changes(was); !strings.HasPrefix(got, "pushes to https://new.invalid/x, https://known.invalid/x") || !strings.Contains(got, " and 4 more") {
		t.Errorf("a new address among many: %q", got)
	}
	if got := Places(""); got != "nowhere" {
		t.Errorf("no address is shown as %q", got)
	}
	if got := List(make([]string, maxListed+3)); !strings.HasSuffix(got, " and 3 more") {
		t.Errorf("a long list ends in %q", got[len(got)-20:])
	}
}

// Git repeats addresses in its messages, with all that is in them.
func TestHideCredentialsInMessages(t *testing.T) {
	for in, want := range map[string]string{
		"nothing to hide": "nothing to hide",
		"fatal: unable to access 'https://me:secret@h.invalid/x.git/': no": "fatal: unable to access 'https://h.invalid/x.git/': no",
		"unable to access 'https://h.invalid/x.git?token=secret/': no":     "unable to access 'https://h.invalid/x.git?...': no",
		"see https://docs.invalid/page#section for help":                   "see https://docs.invalid/page#section for help",
		"https://a:secret@one.invalid/x and ssh://b:se@cret@two.invalid/y": "https://one.invalid/x and ssh://two.invalid/y",
	} {
		if got := HideCredentials(in); got != want {
			t.Errorf("HideCredentials(%q) = %q, want %q", in, got, want)
		}
	}
}

func TestCleanNameHidesCredentials(t *testing.T) {
	for name, want := range map[string]string{
		"user.name":                                 "user.name",
		"url.git@github.com:.insteadof":             "url.git@github.com:.insteadof",
		"http.https://me:secret@h.invalid/.proxy":   "http.https://h.invalid/.proxy",
		"http.https://*.h.invalid.proxy":            "http.https://*.h.invalid.proxy",
		"credential.https://h.invalid.helper":       "credential.https://h.invalid.helper",
		"url.ssh://git:secret@h.invalid/.insteadof": "url.ssh://git@h.invalid/.insteadof",
		"http.https://me:se/cret@h.invalid/.proxy":  "http.an unusual https address.proxy",
	} {
		if got := CleanName(name); got != want {
			t.Errorf("CleanName(%q) = %q, want %q", name, got, want)
		}
	}
}

func TestRouteChangesAndKey(t *testing.T) {
	a := Route{Fetch: "A", Push: "A", Settings: map[string]string{"core.sshcommand": "1"}}
	for name, c := range map[string]struct {
		now          Route
		changes, key string
	}{
		"same":         {a, "", "A"},
		"both moved":   {Route{Fetch: "B", Push: "B", Settings: a.Settings}, "pushes to B instead of A", "B"},
		"push moved":   {Route{Fetch: "A", Push: "B", Settings: a.Settings}, "pushes to B instead of A", "B\x00fetch A"},
		"fetch moved":  {Route{Fetch: "B", Push: "A", Settings: a.Settings}, "fetches from B instead of A", "A\x00fetch B"},
		"setting":      {Route{Fetch: "A", Push: "A", Settings: map[string]string{"core.sshcommand": "2"}}, "reaches A with changed Git settings (core.sshcommand)", "A\x00core.sshcommand 2"},
		"setting gone": {Route{Fetch: "A", Push: "A"}, "reaches A with changed Git settings (core.sshcommand)", "A\x00core.sshcommand "},
		"both":         {Route{Fetch: "B", Push: "B"}, "pushes to B instead of A with changed Git settings (core.sshcommand)", "B\x00core.sshcommand "},
		"remote gone":  {Route{Settings: a.Settings}, "pushes to nowhere instead of A", ""},
	} {
		if got := c.now.Changes(a); got != c.changes {
			t.Errorf("%s: Changes = %q, want %q", name, got, c.changes)
		}
		if got := c.now.Key(a); got != c.key {
			t.Errorf("%s: Key = %q, want %q", name, got, c.key)
		}
	}
	// Nothing to compare with: all that decides where a push goes counts as new.
	if got := a.Changes(Route{}); got != "pushes to A instead of nowhere with changed Git settings (core.sshcommand)" ||
		a.Key(Route{}) != "A\x00core.sshcommand 1" {
		t.Errorf("first remote: %q, key %q", got, a.Key(Route{}))
	}
}

func TestRouteKnowsWherePullRequestsOpen(t *testing.T) {
	a, up := Route{Fetch: "A", Push: "A", PullRequests: "A"}, Route{Fetch: "A", Push: "A", PullRequests: "U"}
	for name, c := range map[string]struct {
		now, before           Route
		changes, key, details string
	}{
		"same":       {a, a, "", "A", ""},
		"all moved":  {Route{Fetch: "B", Push: "B", PullRequests: "B"}, a, "pushes to B instead of A", "B", ""},
		"elsewhere":  {up, a, "opens pull requests in U instead of A", "A\x00pull requests U", "opens pull requests in U"},
		"always did": {up, up, "", "A\x00pull requests U", "opens pull requests in U"},
		"back":       {a, up, "opens pull requests in A instead of U", "A", ""},
		"fetch moved": {Route{Fetch: "B", Push: "A", PullRequests: "B"}, a, "fetches from B instead of A and opens pull requests in B instead of A",
			"A\x00fetch B\x00pull requests B", "fetches from B and opens pull requests in B"},
		"everything": {Route{Fetch: "C", Push: "B", PullRequests: "U", Settings: map[string]string{"http.proxy": "1"}}, a,
			"pushes to B instead of A, fetches from C instead of A and opens pull requests in U instead of A with changed Git settings (http.proxy)",
			"B\x00fetch C\x00pull requests U\x00http.proxy 1",
			"fetches from C, opens pull requests in U and uses Git settings that can change the way there (http.proxy)"},
	} {
		if got := c.now.Changes(c.before); got != c.changes {
			t.Errorf("%s: Changes = %q, want %q", name, got, c.changes)
		}
		if got := c.now.Key(c.before); got != c.key {
			t.Errorf("%s: Key = %q, want %q", name, got, c.key)
		}
		if got := c.now.Details(); got != c.details {
			t.Errorf("%s: Details = %q, want %q", name, got, c.details)
		}
	}
	// Two push addresses are not one push address and something else that was agreed to.
	if two, one := (Route{Fetch: "A\nfetch B", Push: "A\nfetch B"}), (Route{Fetch: "B", Push: "A"}); two.Key(a) == one.Key(a) {
		t.Errorf("two routes share the key %q", one.Key(a))
	}
}

// Only a missing remote may pass for one: any other failure must not look harmless.
func TestReadRouteTellsAMissingRemoteFromAFailure(t *testing.T) {
	failing := func(at string) func(...string) (string, error) {
		return func(args ...string) (string, error) {
			if strings.HasPrefix(strings.Join(args, " "), at) {
				return "", errors.New("git said no")
			}
			return "x\n", nil
		}
	}
	if _, err := ReadRoute(failing("remote get-url --push"), "origin"); !errors.Is(err, ErrNoRemote) || !strings.Contains(err.Error(), "git said no") {
		t.Errorf("missing remote: %v", err)
	}
	for _, at := range []string{"remote get-url --all", "config"} {
		if r, err := ReadRoute(failing(at), "origin"); err == nil || errors.Is(err, ErrNoRemote) || r.Push != "" {
			t.Errorf("%s failed: %+v, %v", at, r, err)
		}
	}
}

func TestReadRouteSeesWhatSteersAPush(t *testing.T) {
	if _, err := exec.LookPath("git"); err != nil {
		t.Skip("git is not installed")
	}
	dir := t.TempDir()
	git := func(args ...string) {
		t.Helper()
		if out, err := exec.Command("git", append([]string{"-C", dir}, args...)...).CombinedOutput(); err != nil {
			t.Fatalf("git %v: %v %s", args, err, out)
		}
	}
	git("init", "-q", ".")
	e := New(dir)
	if r, err := e.Route("origin"); err == nil || r.Push != "" {
		t.Errorf("no remote: %+v %v", r, err)
	}
	git("remote", "add", "origin", "https://me:secret@host.invalid/x.git")
	read := func() Route {
		t.Helper()
		r, err := e.Route("origin")
		if err != nil {
			t.Fatal(err)
		}
		return r
	}
	before := read()
	if before.Push != "https://host.invalid/x.git" || before.Fetch != before.Push {
		t.Fatalf("route %+v", before)
	}
	for _, name := range []string{"http.postBuffer", "user.email", "remote.origin.prune", "remote.origin.gh-resolved", "remote.other.vcs",
		"remote.origin.promisor", "remote.origin.partialclonefilter", "remote.origin.followRemoteHEAD", "remote.origin.glab-resolved",
		"lfs.https://host.invalid/x.git/info/lfs.access"} {
		git("config", name, "1")
		if change := read().Changes(before); change != "" {
			t.Errorf("%s: %q", name, change)
		}
	}
	for _, name := range []string{"remote.origin.receivepack", "remote.origin.vcs", "remote.origin.fetch", "core.sshCommand", "http.proxy",
		"core.askPass", "credential.helper", "credential.https://host.invalid.helper", "push.recurseSubmodules",
		"lfs.url", "lfs.pushurl",
		"http.https://host.invalid/.sslVerify", "http.curloptResolve"} {
		git("config", name, "a-secret-value")
		change := read().Changes(before)
		if !strings.Contains(strings.ToLower(change), strings.ToLower(name)) || strings.Contains(change+read().Key(before), "a-secret-value") {
			t.Errorf("%s: %q, key %q", name, change, read().Key(before))
		}
		git("config", "--unset-all", name)
		if name == "remote.origin.fetch" {
			git("config", name, "+refs/heads/*:refs/remotes/origin/*")
		}
	}
	if change := read().Changes(before); change != "" {
		t.Errorf("after undoing everything: %q", change)
	}

	// Two settings whose names differ only in what is hidden both count.
	git("config", "http.https://a:b@host.invalid/.proxy", "one")
	one := read()
	git("config", "http.https://c:d@host.invalid/.proxy", "two")
	two := read()
	if one.Changes(before) == "" || two.Changes(one) == "" {
		t.Errorf("settings with hidden names: %q, then %q", one.Changes(before), two.Changes(one))
	}
	for range 5 {
		if again := read(); again.Changes(two) != "" {
			t.Fatalf("the same settings differ when read again: %q", again.Changes(two))
		}
	}
}
