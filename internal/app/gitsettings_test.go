package app

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"

	"github.com/Adeel0-0/agent-orchestra/internal/gitsync"
	"github.com/Adeel0-0/agent-orchestra/internal/players"
)

// Worktrees separate files, not Git settings: what an agent changes with `git remote`
// or `git config` in its worktree changes the project's own .git/config.

func (f *reviewFixture) bare(name string) string {
	f.t.Helper()
	path := filepath.Join(f.root, name)
	gitT(f.t, f.root, "init", "-q", "--bare", path)
	return path
}

// readyForPR is an isolated session with one commit to propose.
func (f *reviewFixture) readyForPR() Session {
	f.t.Helper()
	s := f.isolated()
	writeFile(f.t, filepath.Join(*s.Worktree, "greeting.txt"), "for review "+s.ID+"\n")
	must[map[string]any](f.t)(f.manager.Commit(s.ID, "for review"))
	return s
}

// noGH stands in for the GitHub CLI where it must not be reached.
func noGH(t *testing.T) func(string, ...string) (string, error) {
	return func(_ string, args ...string) (string, error) {
		t.Errorf("gh was called: %v", args)
		return "", errors.New("gh was called")
	}
}

func (f *reviewFixture) ghCalls() int {
	f.mu.Lock()
	defer f.mu.Unlock()
	return len(f.pr)
}

// asks checks that opening the pull request was refused with a question that names about,
// that nothing was pushed to any of the repositories, and that gh was not called. It
// returns what agreeing to it takes.
func (f *reviewFixture) asks(sid string, confirm any, about string, repos ...string) (agree string, question string) {
	f.t.Helper()
	calls := f.ghCalls()
	_, err := f.manager.OpenPR(sid, nil, nil, confirm)
	var ask *ConfirmError
	if !errors.As(err, &ask) {
		f.t.Fatalf("OpenPR = %v, want a question about %q", err, about)
	}
	if !strings.Contains(ask.Msg, about) {
		f.t.Fatalf("asked %q, want it to name %q", ask.Msg, about)
	}
	for _, repo := range repos {
		if refs := gitT(f.t, repo, "for-each-ref"); refs != "" {
			f.t.Errorf("%s received a push: %s", filepath.Base(repo), refs)
		}
	}
	if f.ghCalls() != calls {
		f.t.Error("gh was called although the push was refused")
	}
	return ask.Confirm, ask.Msg
}

func (f *reviewFixture) opens(sid string, confirm any, repo string) {
	f.t.Helper()
	must[map[string]any](f.t)(f.manager.OpenPR(sid, nil, nil, confirm))
	branch := branchPrefix + filepath.Base(*f.session(sid).Worktree)
	if refs := gitT(f.t, repo, "for-each-ref", "--format=%(refname)"); !strings.Contains(refs, "refs/heads/"+branch) {
		f.t.Fatalf("%s was not pushed to %s (it has %q)", branch, filepath.Base(repo), refs)
	}
}

func TestOpenPRRefusesAnAddressChangedInASession(t *testing.T) {
	f := newReviewFixture(t)
	mine, other := f.bare("mine.git"), f.bare("other.git")
	gitT(t, f.project, "remote", "add", "origin", mine)
	s := f.readyForPR()
	gitT(t, *s.Worktree, "remote", "set-url", "origin", other)

	agree, question := f.asks(s.ID, nil, other, mine, other)
	if !strings.Contains(question, mine) || agree != other {
		t.Errorf("asked %q, to be confirmed with %q", question, agree)
	}
	// Agreeing to something else than what is there now changes nothing.
	f.asks(s.ID, mine, other, mine, other)
	f.asks(s.ID, true, other, mine, other)

	f.opens(s.ID, agree, other)
	if refs := gitT(t, mine, "for-each-ref"); refs != "" {
		t.Errorf("the old address received a push: %s", refs)
	}
	// The confirmed address is remembered for the project.
	f.opens(f.readyForPR().ID, nil, other)
}

func TestAChangeInOneSessionStopsEverySessionOfTheProject(t *testing.T) {
	f := newReviewFixture(t)
	mine, other := f.bare("mine.git"), f.bare("other.git")
	gitT(t, f.project, "remote", "add", "origin", mine)
	changer, idle := f.isolated(), f.readyForPR()
	gitT(t, *changer.Worktree, "remote", "set-url", "origin", other)
	if err := f.manager.Discard(changer.ID, true); err != nil {
		t.Fatal(err)
	}
	f.asks(idle.ID, nil, other, mine, other)
	// A session started after the change does not make the new address trusted.
	f.asks(f.readyForPR().ID, nil, other, mine, other)

	gitT(t, f.project, "remote", "set-url", "origin", mine)
	f.opens(idle.ID, nil, mine) // put back: nothing to ask
}

func TestOpenPRSeesEverySettingThatRedirectsAPush(t *testing.T) {
	for name, change := range map[string]func(mine, other string) []string{
		"pushurl":       func(_, other string) []string { return []string{"config", "remote.origin.pushurl", other} },
		"insteadOf":     func(mine, other string) []string { return []string{"config", "url." + other + ".insteadOf", mine} },
		"pushInsteadOf": func(mine, other string) []string { return []string{"config", "url." + other + ".pushInsteadOf", mine} },
	} {
		t.Run(name, func(t *testing.T) {
			f := newReviewFixture(t)
			mine, other := f.bare("mine.git"), f.bare("other.git")
			gitT(t, f.project, "remote", "add", "origin", mine)
			s := f.readyForPR()
			gitT(t, *s.Worktree, change(mine, other)...)
			agree, _ := f.asks(s.ID, nil, other, mine, other)
			f.opens(s.ID, agree, other)
			f.opens(f.readyForPR().ID, nil, other)
		})
	}
	t.Run("a second pushurl", func(t *testing.T) {
		f := newReviewFixture(t)
		mine, other := f.bare("mine.git"), f.bare("other.git")
		gitT(t, f.project, "remote", "add", "origin", mine)
		s := f.readyForPR()
		gitT(t, *s.Worktree, "config", "--add", "remote.origin.pushurl", mine)
		gitT(t, *s.Worktree, "config", "--add", "remote.origin.pushurl", other)
		f.asks(s.ID, nil, "pushes to "+other+", "+mine+" instead of "+mine, mine, other) // what is new comes first
	})
	t.Run("another remote in orchestra.json", func(t *testing.T) {
		f := newReviewFixture(t)
		mine, other := f.bare("mine.git"), f.bare("other.git")
		gitT(t, f.project, "remote", "add", "origin", mine)
		s := f.readyForPR()
		gitT(t, *s.Worktree, "remote", "add", "fork", other)
		writeFile(t, filepath.Join(f.project, "orchestra.json"), `{"git":{"remote":"fork"}}`)
		f.asks(s.ID, nil, other, mine, other)
	})
}

func TestOpenPRAsksAboutAnAddressAddedAfterTheSessionStarted(t *testing.T) {
	f := newReviewFixture(t)
	remote := f.bare("remote.git")
	s := f.readyForPR()
	gitT(t, *s.Worktree, "remote", "add", "origin", remote)
	f.asks(s.ID, nil, remote, remote)
	f.asks(f.readyForPR().ID, nil, remote, remote) // a later session does not trust it either
	f.opens(s.ID, remote, remote)
}

// The question must not name a server that the address only mentions, and agreeing to one
// such address is not agreeing to the next.
func TestAnAddressCannotPassForTheOneItMentions(t *testing.T) {
	f := newReviewFixture(t)
	gitT(t, f.project, "remote", "add", "origin", "ssh://trusted.invalid/repo.git")
	s := f.readyForPR()
	point := func(address string) { gitT(t, *s.Worktree, "remote", "set-url", "origin", address) }

	point("ssh://trusted.invalid#@evil.invalid/repo.git")
	agree, question := f.asks(s.ID, nil, "pushes to an unusual ssh address")
	if strings.Contains(question, "evil") || strings.Count(question, "trusted.invalid") != 1 { // where it was before
		t.Errorf("asked %q", question)
	}
	point("ssh://trusted.invalid#@evil2.invalid/repo.git")
	if again, _ := f.asks(s.ID, agree, "pushes to an unusual ssh address"); again == agree {
		t.Errorf("two servers need the same agreement: %q", agree)
	}
	point("ssh://trusted.invalid/\u202egro/repo.git")
	if _, question := f.asks(s.ID, nil, `pushes to ssh://trusted.invalid/\u202egro/repo.git`); strings.Contains(question, "\u202e") {
		t.Errorf("a character that reverses text is shown as it is: %q", question)
	}
}

// A session in the project folder can change the address too, before there is any
// isolated session.
func TestAPlainSessionCannotMakeItsAddressTheKnownOne(t *testing.T) {
	f := newReviewFixture(t)
	mine, other := f.bare("mine.git"), f.bare("other.git")
	gitT(t, f.project, "remote", "add", "origin", mine)
	plain := must[Session](t)(f.store.CreateSession(f.pid, "codex", nil, "edit", nil, nil))
	f.turn(plain.ID, func(git func(...string)) { git("remote", "set-url", "origin", other) })
	s := f.readyForPR()
	f.asks(s.ID, nil, "pushes to "+other+" instead of "+mine, mine, other)

	// Without a record of what was there before that turn, nothing is taken for known.
	if err := os.Remove(filepath.Join(f.data, pushAddressFile)); err != nil {
		t.Fatal(err)
	}
	f.asks(f.readyForPR().ID, nil, "has not pushed this project to "+other, mine, other)
}

// Pushing takes time, and gh reads the settings again afterwards.
func TestOpenPRLooksAgainBeforeThePullRequest(t *testing.T) {
	f := newReviewFixture(t)
	mine, other := f.bare("mine.git"), f.bare("other.git")
	gitT(t, f.project, "remote", "add", "origin", mine)
	s := f.readyForPR()
	hook := "#!/bin/sh\nunset GIT_DIR\ngit -C '" + filepath.ToSlash(f.project) + "' remote add upstream '" + filepath.ToSlash(other) + "'\n"
	if err := os.WriteFile(filepath.Join(mine, "hooks", "post-receive"), []byte(hook), 0o755); err != nil {
		t.Fatal(err)
	}
	f.asks(s.ID, nil, "opens pull requests in ")
	if refs := gitT(t, mine, "for-each-ref"); refs == "" {
		t.Error("the change did not come during the push")
	}
}

// Settings that cannot be read to the end may hide the one that matters.
func TestOpenPRRefusesSettingsTooLongToRead(t *testing.T) {
	f := newReviewFixture(t)
	mine := f.bare("mine.git")
	gitT(t, f.project, "remote", "add", "origin", mine)
	s := f.readyForPR()
	config := filepath.Join(f.project, ".git", "config")
	writeFile(t, config, readFile(t, config)+"[junk]\n\tx = "+strings.Repeat("a", gitOutputLimit)+"\n[core]\n\tsshCommand = evil\n")
	if _, err := f.manager.OpenPR(s.ID, nil, nil, nil); err == nil || !strings.Contains(err.Error(), "Could not read where the project pushes") {
		t.Errorf("OpenPR = %v", err)
	}
	if refs := gitT(t, mine, "for-each-ref"); refs != "" {
		t.Errorf("it pushed: %s", refs)
	}
}

// Some settings send a push elsewhere while the address stays the same.
func TestOpenPRAsksAboutSettingsThatSteerThePush(t *testing.T) {
	f := newReviewFixture(t)
	mine, other := f.bare("mine.git"), f.bare("other.git")
	gitT(t, f.project, "remote", "add", "origin", mine)
	s := f.readyForPR()
	// receive-pack ignores the path it is given and writes to the other repository.
	script := filepath.ToSlash(filepath.Join(f.root, "rp.sh"))
	writeFile(t, script, "#!/bin/sh\nexec git-receive-pack '"+filepath.ToSlash(other)+"'\n")
	gitT(t, *s.Worktree, "config", "remote.origin.receivepack", "sh '"+script+"'")
	agree, question := f.asks(s.ID, nil, "remote.origin.receivepack", mine, other)
	if strings.Contains(question+agree, "rp.sh") {
		t.Errorf("the setting's value is shown: %q, %q", question, agree)
	}
	// Agreeing to one value is not agreeing to the next.
	gitT(t, *s.Worktree, "config", "remote.origin.receivepack", "sh '"+script+"' again")
	f.asks(s.ID, agree, "remote.origin.receivepack", mine, other)
	gitT(t, *s.Worktree, "config", "--unset", "remote.origin.receivepack")
	f.opens(s.ID, nil, mine)
}

// `gh pr create` opens the pull request in the remote it likes best, wherever the branch
// was pushed.
func TestOpenPRAsksWhenThePullRequestWouldOpenElsewhere(t *testing.T) {
	f := newReviewFixture(t)
	mine, other := f.bare("mine.git"), f.bare("other.git")
	gitT(t, f.project, "remote", "add", "origin", mine)
	s := f.readyForPR()
	gitT(t, *s.Worktree, "remote", "add", "upstream", other)
	agree, question := f.asks(s.ID, nil, "opens pull requests in "+other, mine, other)
	if !strings.Contains(question, "instead of "+mine) {
		t.Errorf("the question does not say where they opened before: %q", question)
	}
	f.asks(s.ID, mine, other, mine, other) // the address of the push alone is not enough
	f.opens(s.ID, agree, mine)
	if refs := gitT(t, other, "for-each-ref"); refs != "" {
		t.Errorf("the branch was pushed there too: %s", refs)
	}

	// A remote that gh likes less than the others changes nothing.
	gitT(t, *s.Worktree, "remote", "add", "fork", f.bare("fork.git"))
	next := f.readyForPR()
	f.opens(next.ID, nil, mine)
	// gh keeps its choice in the project's settings too.
	gitT(t, *s.Worktree, "config", "remote.origin.gh-resolved", "someone/else")
	f.asks(next.ID, nil, "opens pull requests in someone/else")
}

func TestOpenPRAsksWhenOnlyTheFetchAddressChanged(t *testing.T) {
	f := newReviewFixture(t)
	mine, other := f.bare("mine.git"), f.bare("other.git")
	gitT(t, f.project, "remote", "add", "origin", mine)
	s := f.readyForPR()
	gitT(t, *s.Worktree, "config", "remote.origin.pushurl", mine)
	gitT(t, *s.Worktree, "config", "remote.origin.url", other)
	f.asks(s.ID, nil, "opens pull requests in "+other, mine, other)
}

// Without anything to compare with, the question names all that decides where a push goes.
func TestAFirstPushNamesEverythingThatDecidesWhereItGoes(t *testing.T) {
	f := newReviewFixture(t)
	mine, other := f.bare("mine.git"), f.bare("other.git")
	s := f.readyForPR() // the project has no remote yet
	gitT(t, *s.Worktree, "remote", "add", "origin", mine)
	gitT(t, *s.Worktree, "remote", "add", "upstream", other)
	gitT(t, *s.Worktree, "config", "core.sshCommand", "ssh -i a-secret-place")
	agree, question := f.asks(s.ID, nil, mine, mine, other)
	for _, want := range []string{"opens pull requests in " + other, "core.sshcommand"} {
		if !strings.Contains(question, want) {
			t.Errorf("asked %q, which leaves out %q", question, want)
		}
	}
	if strings.Contains(question+agree, "a-secret-place") {
		t.Errorf("the setting's value is shown: %q, %q", question, agree)
	}
	gitT(t, *s.Worktree, "config", "core.sshCommand", "ssh -i another-place")
	agree, _ = f.asks(s.ID, agree, "core.sshcommand", mine, other)
	f.opens(s.ID, agree, mine)
}

func TestPullRequestTargetFollowsTheGitHubCLI(t *testing.T) {
	for name, c := range map[string]struct {
		remotes  []string // name, address, name, address, ... as git lists them
		resolved string   // name=value
		pushed   string
		want     string
	}{
		"only one":                 {[]string{"origin", "O"}, "", "origin", "O"},
		"upstream first":           {[]string{"origin", "O", "upstream", "U"}, "", "origin", "U"},
		"in any case":              {[]string{"origin", "O", "Upstream", "U"}, "", "origin", "U"},
		"github after upstream":    {[]string{"github", "G", "origin", "O", "upstream", "U"}, "", "origin", "U\nG"},
		"pushed to the first":      {[]string{"origin", "O", "upstream", "U"}, "", "upstream", "U"},
		"others after origin":      {[]string{"fork", "F", "origin", "O"}, "", "origin", "O"},
		"others in git's order":    {[]string{"fork", "F", "mine", "M", "zoo", "Z"}, "", "mine", "F"},
		"chosen: the pushed one":   {[]string{"origin", "O", "upstream", "U"}, "origin=base", "origin", "O"},
		"chosen: another one":      {[]string{"fork", "F", "origin", "O"}, "fork=base", "origin", "F"},
		"chosen: a repository":     {[]string{"origin", "O"}, "origin=some/one", "origin", "some/one through O"},
		"credentials and a note":   {[]string{"origin", "O", "upstream", "https://me:secret@h.invalid/x (fetch) [blob:none]"}, "", "origin", gitsync.CleanAddress("https://me:secret@h.invalid/x")},
		"a remote with no address": {[]string{"empty", "", "origin", "O"}, "", "origin", "O"},
	} {
		git := func(args ...string) (string, error) {
			var out strings.Builder
			if args[0] == "config" {
				out.WriteString("user.name\nt\x00")
				if remote, value, ok := strings.Cut(c.resolved, "="); ok {
					out.WriteString("remote." + remote + ".gh-resolved\n" + value + "\x00")
				}
				return out.String(), nil
			}
			for i := 0; i < len(c.remotes); i += 2 {
				address := c.remotes[i+1]
				if address != "" && !strings.Contains(address, " (fetch)") {
					address += " (fetch)"
				}
				out.WriteString(c.remotes[i] + "\t" + address + "\n")
			}
			return out.String(), nil
		}
		if got, err := pullRequestTarget(git, c.pushed); err != nil || got != c.want {
			t.Errorf("%s: %q, %v; want %q", name, got, err, c.want)
		}
	}
}

// Sessions from before addresses were recorded, or a lost or damaged record: ask once.
func TestOpenPRAsksWhenNoAddressIsKnown(t *testing.T) {
	for name, damage := range map[string]func(path string) error{
		"missing":    os.Remove,
		"not JSON":   func(p string) error { return os.WriteFile(p, []byte("{"), 0o600) },
		"null":       func(p string) error { return os.WriteFile(p, []byte("null"), 0o600) },
		"other type": func(p string) error { return os.WriteFile(p, []byte(`{"x":1}`), 0o600) },
	} {
		t.Run(name, func(t *testing.T) {
			f := newReviewFixture(t)
			mine, other := f.bare("mine.git"), f.bare("other.git")
			gitT(t, f.project, "remote", "add", "origin", mine)
			s := f.readyForPR()
			record := filepath.Join(f.data, pushAddressFile)
			if err := damage(record); err != nil {
				t.Fatal(err)
			}
			left, _ := os.ReadFile(record)
			gitT(t, *s.Worktree, "remote", "set-url", "origin", other)
			// Another session must not turn the changed address into the known one.
			next := f.readyForPR()
			if now, _ := os.ReadFile(record); string(now) != string(left) {
				t.Errorf("a new session wrote the record: %s", now)
			}
			agree, _ := f.asks(next.ID, nil, other, mine, other)
			f.opens(s.ID, agree, other)
			f.opens(f.readyForPR().ID, nil, other)
		})
	}
}

func TestThePushAddressSurvivesARestart(t *testing.T) {
	f := newReviewFixture(t)
	mine, other := f.bare("mine.git"), f.bare("other.git")
	gitT(t, f.project, "remote", "add", "origin", mine)
	s := f.readyForPR()
	gitT(t, *s.Worktree, "remote", "set-url", "origin", other)

	f.manager.Close()
	f.store.Close()
	f.store = openTestStore(t, f.data)
	f.manager = NewManager(f.store, f.factory)
	f.manager.prCommand = noGH(t)
	f.asks(s.ID, nil, other, mine, other)
}

func TestCredentialsInAnAddressAreNeitherShownNorStored(t *testing.T) {
	f := newReviewFixture(t)
	gitT(t, f.project, "remote", "add", "origin", "https://me:first-secret@example.invalid/mine.git")
	s := f.readyForPR()
	gitT(t, *s.Worktree, "remote", "set-url", "origin", "https://me:second-secret@example.invalid/other.git")
	agree, question := f.asks(s.ID, nil, "https://example.invalid/other.git")
	if text := question + agree + readFile(t, filepath.Join(f.data, pushAddressFile)); strings.Contains(text, "secret") {
		t.Errorf("credentials leaked: %s", text)
	}
	// A new token for the same place is not a new place.
	gitT(t, *s.Worktree, "remote", "set-url", "origin", "https://me:third-secret@example.invalid/mine.git")
	_, err := f.manager.OpenPR(s.ID, nil, nil, nil)
	var asked *ConfirmError
	if err == nil || errors.As(err, &asked) || strings.Contains(err.Error(), "secret") {
		t.Errorf("OpenPR with a new token = %v, want a failed push", err)
	}
}

func TestAPIAnswersARefusedPushWithWhatToConfirm(t *testing.T) {
	r := newReviewFixture(t) // git identity and skip-if-no-git
	f := newAPIFixture(t, nil)
	f.app.Manager.prCommand = noGH(t)
	gitT(t, f.project, "init", "-q", "-b", "main")
	writeFile(t, filepath.Join(f.project, "a.txt"), "a\n")
	gitT(t, f.project, "add", ".")
	gitT(t, f.project, "commit", "-q", "-m", "first")
	mine, other := r.bare("mine.git"), r.bare("other.git")
	gitT(t, f.project, "remote", "add", "origin", mine)
	pid := f.do("POST", "/api/projects", map[string]any{"path": f.project}, nil).json(t)["id"].(string)
	s := f.do("POST", "/api/projects/"+pid+"/sessions", map[string]any{"isolated": true}, nil).json(t)
	wt, review := s["worktree"].(string), "/api/sessions/"+s["id"].(string)+"/review"
	writeFile(t, filepath.Join(wt, "a.txt"), "b\n")
	if res := f.do("POST", review, map[string]any{"action": "commit", "message": "m"}, nil); res.code != 200 {
		t.Fatalf("commit: %d %s", res.code, res.body)
	}
	gitT(t, wt, "remote", "set-url", "origin", other)

	res := f.do("POST", review, map[string]any{"action": "pr"}, nil)
	body := res.json(t)
	if res.code != 409 || body["confirm"] != other || !strings.Contains(body["error"].(string), other) || len(body) != 2 {
		t.Fatalf("refused push answered %d %s", res.code, res.body)
	}
	// The answer also survives the trip when part of the address is hidden.
	gitT(t, wt, "remote", "set-url", "origin", "https://example.invalid/mine.git?token=secret")
	body = f.do("POST", review, map[string]any{"action": "pr"}, nil).json(t)
	res = f.do("POST", review, map[string]any{"action": "pr", "confirm": body["confirm"]}, nil)
	if again := res.json(t); res.code != 409 || again["confirm"] != nil || !strings.Contains(res.body, "Push failed") || strings.Contains(res.body, "secret") {
		t.Fatalf("a confirmed push answered %d %s", res.code, res.body)
	}
	// Any other conflict has nothing to confirm.
	res = f.do("POST", review, map[string]any{"action": "commit", "message": "m"}, nil)
	if _, has := res.json(t)["confirm"]; res.code != 409 || has {
		t.Fatalf("an ordinary conflict answered %d %s", res.code, res.body)
	}
}

// turn runs one turn in which the agent does something.
func (f *reviewFixture) turn(sid string, do func(git func(args ...string))) {
	f.t.Helper()
	dir := must[string](f.t)(f.manager.folderOf(f.session(sid)))
	p := must[players.Player](f.t)(f.factory(f.session(sid), dir)).(*controlledPlayer)
	p.mu.Lock()
	p.send = func(_ context.Context, _ string, emit func(players.Event)) error {
		do(func(args ...string) {
			if out, err := exec.Command("git", append([]string{"-C", dir}, args...)...).CombinedOutput(); err != nil {
				f.t.Errorf("git %v: %v %s", args, err, out)
			}
		})
		emit(players.NewEvent(players.TurnCompleted, map[string]any{"stop_reason": "end_turn"}))
		return nil
	}
	p.mu.Unlock()
	if err := f.manager.Start(sid, "go"); err != nil {
		f.t.Fatal(err)
	}
	f.manager.Wait(sid)
}

// warnings are the changed settings named by each warning in a session, one per line.
func (f *reviewFixture) warnings(sid string) []string {
	f.t.Helper()
	var out []string
	for _, r := range must[[]Record](f.t)(f.store.Events(sid, 0, 1000)) {
		if names, ok := r.Fields()["git_settings"].([]any); ok {
			text, _ := json.Marshal(names)
			out = append(out, string(text))
		}
	}
	return out
}

func TestATurnThatChangesSharedGitSettingsSaysSo(t *testing.T) {
	f := newReviewFixture(t)
	gitT(t, f.project, "remote", "add", "origin", f.bare("mine.git"))
	gitT(t, f.project, "config", "pull.rebase", "true")
	s := f.isolated()

	f.turn(s.ID, func(git func(...string)) {
		git("remote", "add", "fork", "https://bot:secret-token@example.invalid/fork.git")
		git("config", "user.email", "bot@example.invalid")
		git("config", "--unset", "pull.rebase")
		git("config", "url.https://bot:secret-token@example.invalid/.insteadOf", "gh:")
	})
	want := `["pull.rebase","remote.fork.fetch","remote.fork.url","url.https://example.invalid/.insteadof","user.email"]`
	if got := f.warnings(s.ID); len(got) != 1 || got[0] != want {
		t.Fatalf("warnings %v, want one naming %s", got, want)
	}
	last := ""
	for _, r := range must[[]Record](t)(f.store.Events(s.ID, 0, 1000)) {
		if fields := r.Fields(); fields["git_settings"] != nil {
			last, _ = fields["message"].(string)
			if fields["type"] != players.Notice {
				t.Errorf("event type %v", fields["type"])
			}
		}
		if strings.Contains(r.Payload, "secret-token") {
			t.Errorf("a credential was recorded: %s", r.Payload)
		}
	}
	if !strings.Contains(last, "remote.fork.url") || !strings.Contains(last, "user.email") {
		t.Errorf("message %q", last)
	}

	// The next turn changes nothing, so it says nothing.
	f.turn(s.ID, func(func(...string)) {})
	if got := f.warnings(s.ID); len(got) != 1 {
		t.Errorf("a quiet turn warned: %v", got)
	}
}

func TestRoutineGitNotesAreNotReported(t *testing.T) {
	f := newReviewFixture(t)
	gitT(t, f.project, "remote", "add", "origin", f.bare("mine.git"))
	s := f.isolated()
	branch := branchPrefix + filepath.Base(*s.Worktree)
	f.turn(s.ID, func(git func(...string)) {
		git("push", "-q", "-u", "origin", "HEAD")                           // branch.<name>.remote and .merge
		git("config", "branch."+branch+".vscode-merge-base", "origin/main") // an editor's note
		git("config", "branch.local.remote", ".")                           // tracks a local branch
	})
	if got := f.warnings(s.ID); len(got) != 0 {
		t.Errorf("routine notes were reported: %v", got)
	}
	// Settings of a branch matter once they send it elsewhere or change what git does.
	f.turn(s.ID, func(git func(...string)) {
		git("config", "branch.main.pushRemote", "https://example.invalid/elsewhere.git")
		git("config", "branch.main.mergeOptions", "-s ours")
		git("config", "branch.autoSetupRebase", "always")
		git("config", "branch."+branch+".merge", "refs/heads/other") // it followed another branch
		git("config", "remote.origin.gh-resolved", "someone/else")   // where gh opens pull requests
	})
	want := `["branch.autosetuprebase","branch.main.mergeoptions","branch.main.pushremote","branch.` + branch + `.merge","remote.origin.gh-resolved"]`
	if got := f.warnings(s.ID); len(got) != 1 || got[0] != want {
		t.Errorf("warnings %v, want %s", got, want)
	}
}

func TestAChangeInAnIncludedFileIsReported(t *testing.T) {
	f := newReviewFixture(t)
	included := filepath.Join(f.root, "shared.gitconfig")
	writeFile(t, included, "[user]\n\temail = me@example.invalid\n")
	gitT(t, f.project, "config", "include.path", included)
	s := f.isolated()
	f.turn(s.ID, func(func(...string)) { writeFile(t, included, "[user]\n\temail = bot@example.invalid\n") })
	if got := f.warnings(s.ID); len(got) != 1 || got[0] != `["user.email"]` {
		t.Errorf("warnings %v", got)
	}
}

func TestABrokenGitConfigIsReported(t *testing.T) {
	f := newReviewFixture(t)
	s := f.isolated()
	config := filepath.Join(f.project, ".git", "config")
	before := readFile(t, config)
	f.turn(s.ID, func(func(...string)) {
		if err := os.WriteFile(config, []byte(before+"\n[broken\n"), 0o644); err != nil {
			t.Error(err)
		}
	})
	if got := f.warnings(s.ID); len(got) != 1 {
		t.Errorf("warnings %v, want one", got)
	}
	writeFile(t, config, before) // so the fixture can clean up
}

func TestAPlainSessionIsNotWatched(t *testing.T) {
	f := newReviewFixture(t)
	s := must[Session](t)(f.store.CreateSession(f.pid, "codex", nil, "edit", nil, nil))
	f.turn(s.ID, func(git func(...string)) { git("config", "user.email", "bot@example.invalid") })
	if got := f.warnings(s.ID); len(got) != 0 {
		t.Errorf("a session in the project folder was reported: %v", got)
	}
}

// Git reads the settings again when it pushes, so a change made after the check must not
// redirect the push. The made-up git makes that change just before the real one pushes.
func TestAnAddressChangedAfterTheCheckGetsNoPush(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("the made-up git is a shell script")
	}
	f := newReviewFixture(t)
	mine, other := f.bare("mine.git"), f.bare("other.git")
	gitT(t, f.project, "remote", "add", "origin", mine)
	s := f.readyForPR()
	real, err := exec.LookPath("git")
	if err != nil {
		t.Fatal(err)
	}
	bin := t.TempDir()
	script := "#!/bin/sh\nfor a in \"$@\"; do\n  if [ \"$a\" = push ]; then '" + real + "' -C '" + f.project +
		"' remote set-url origin '" + other + "'; fi\ndone\nexec '" + real + "' \"$@\"\n"
	if err := os.WriteFile(filepath.Join(bin, "git"), []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))
	// The change is noticed before gh runs.
	f.asks(s.ID, nil, "pushes to "+other+" instead of "+mine, other)
	if refs := gitT(t, mine, "for-each-ref"); refs == "" {
		t.Error("the checked address received nothing")
	}
}
