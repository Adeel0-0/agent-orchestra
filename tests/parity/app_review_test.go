package parity

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"runtime"
	"strconv"
	"strings"
	"testing"
	"time"
)

// The review route (PR 3D-2): commit, discard, merge, pull request and verify on
// isolated sessions, and the review state. Both tools run in "agents" mode. Each gets
// its own copy of one git project (fixed dates, so the commits have the same hashes), a
// bare repository in the test's folder as the remote, and a made-up `gh` first on PATH
// that only prints its arguments: no real remote or GitHub account is reached.
//
// Normalised as in app_turns_test.go, and: {folder} and {data} for the server's own
// folders, {id} for a worktree's random name (also in its branch), {commit} for the
// short hash of a commit a server made, {merged} for a session that starts from such a
// commit, and {seconds} for how long Verify took.

const (
	verifyLimit = 60 * time.Second
	// stopAtFirstEnv makes the test stop at the first difference, which is all the
	// broken tools need.
	stopAtFirstEnv = "PARITY_STOP_AT_FIRST"
)

var (
	reviewWorktree = regexp.MustCompile(`(worktrees(?:/|\\\\)(?:\{new-[0-9]+\}(?:/|\\\\))?)[0-9a-f]{8}\b`)
	reviewBranch   = regexp.MustCompile(`orchestra/[0-9a-f]{8}`)
	reviewCommit   = regexp.MustCompile(`("commit": ?"|Committed )[0-9a-f]{7,12}\b`)
	reviewBase     = regexp.MustCompile(`"base_commit":"[0-9a-f]{40}"`)
	reviewTime     = regexp.MustCompile(`("duration_seconds": )[0-9][0-9.eE+-]*|( in )[0-9]+\.[0-9]s"`)
)

// reviewServer is one tool, with its sessions' worktrees.
type reviewServer struct {
	*turnServer
	worktrees []string // "" for a session in the project folder
	remote    string
	first     string // the project's first commit, the same on both servers
}

// reviewStep is one step: something done to the server's folders, then a request, or
// (verified > 0) waiting until that many Verify results are in {sid}'s journal.
type reviewStep struct {
	name         string
	do           func(t *testing.T, s *reviewServer)
	method, raw  string
	status       string // what the reference must answer, if set
	newSession   bool
	verified     int
	verifiedSess int
}

// inner is v's JSON text without its quotes, as it appears inside a longer text.
func inner(v string) string {
	q := jsonText(v)
	return q[1 : len(q)-1]
}

func (s *reviewServer) hide(text string) string {
	// Error texts can name a folder by its resolved path: CI's temporary folder has a
	// short Windows name (RUNNER~1). Config errors also lower-case it on Windows.
	for _, p := range [][2]string{{project(s), "{folder}"}, {s.data, "{data}"}, {s.remote, "{remote}"}} {
		for _, form := range rootForms(p[0]) {
			text = strings.ReplaceAll(text, form, p[1])
			text = strings.ReplaceAll(text, strings.ToLower(form), p[1])
		}
	}
	text = reviewWorktree.ReplaceAllString(text, "${1}{id}")
	text = reviewBranch.ReplaceAllString(text, "orchestra/{id}")
	text = reviewCommit.ReplaceAllString(text, "${1}{commit}")
	text = reviewBase.ReplaceAllStringFunc(text, func(m string) string {
		if strings.Contains(m, s.first) {
			return m
		}
		return `"base_commit":"{merged}"`
	})
	return reviewTime.ReplaceAllString(text, "${1}${2}{seconds}")
}

func (s *reviewServer) normalizeReview(t *testing.T, ex appExchange) appExchange {
	t.Helper()
	raw := len(ex.Body)
	ex = s.norm.apply(t, ex) // also checks Content-Length when it changes the body
	if body := s.hide(ex.Body); body != ex.Body {
		for i, h := range ex.Headers {
			if length, ok := strings.CutPrefix(h, "Content-Length: "); ok && length != "{length}" {
				if length != strconv.Itoa(raw) {
					t.Errorf("Content-Length %s, but the body has %d bytes", length, raw)
				}
				ex.Headers[i] = "Content-Length: {length}"
			}
		}
		ex.Body = body
	}
	return ex
}

func (s *reviewServer) run(t *testing.T, st reviewStep) appExchange {
	t.Helper()
	if st.do != nil {
		st.do(t, s)
	}
	if st.verified > 0 {
		s.waitVerified(t, st.verifiedSess, st.verified)
		return appExchange{}
	}
	ex := s.send(t, st.method, s.fillIDs(st.raw))
	if st.newSession {
		var made struct {
			ID       string
			Worktree *string
		}
		if err := json.Unmarshal([]byte(ex.Body), &made); err != nil || made.ID == "" {
			t.Fatalf("%s: %s answered %s %s", s.tool, st.name, ex.Status, ex.Body)
		}
		s.sessions = append(s.sessions, made.ID)
		if made.Worktree == nil {
			made.Worktree = new(string)
		}
		s.worktrees = append(s.worktrees, *made.Worktree)
	}
	return s.normalizeReview(t, ex)
}

func (s *reviewServer) waitVerified(t *testing.T, i, n int) {
	t.Helper()
	deadline := time.Now().Add(verifyLimit)
	for strings.Count(s.command(t, "journal "+s.sessions[i]), `"type": "verify.result"`) < n {
		if time.Now().After(deadline) {
			t.Fatalf("%s: Verify number %d of session %d did not end within %s", s.tool, n, i, verifyLimit)
		}
		time.Sleep(20 * time.Millisecond)
	}
}

// waitAsked waits until the made-up agent of session i asked for a permission: its turn
// has begun then.
func (s *reviewServer) waitAsked(t *testing.T, i int) {
	t.Helper()
	deadline := time.Now().Add(turnSettleLimit)
	for !strings.Contains(s.command(t, "journal "+s.sessions[i]), "permission.requested") {
		if time.Now().After(deadline) {
			t.Fatalf("%s: session %d asked for nothing within %s", s.tool, i, turnSettleLimit)
		}
		time.Sleep(20 * time.Millisecond)
	}
}

func (s *reviewServer) reviewJournal(t *testing.T, i int) string {
	t.Helper()
	text, ok := strings.CutPrefix(s.command(t, "journal "+s.sessions[i]), "journal ")
	if !ok {
		t.Fatalf("%s: no journal for session %d", s.tool, i)
	}
	text = tsPattern.ReplaceAllString(text, `"timestamp": {ts}`)
	return s.normalizeReview(t, appExchange{Body: strings.ReplaceAll(text, "\t", "\n")}).Body
}

func runGit(t *testing.T, dir string, args ...string) string {
	t.Helper()
	cmd := exec.Command("git", append([]string{"-C", dir}, args...)...)
	cmd.Env = append(os.Environ(), "GIT_AUTHOR_DATE=2026-01-02T03:04:05Z", "GIT_COMMITTER_DATE=2026-01-02T03:04:05Z")
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("git %v: %v\n%s", args, err, out)
	}
	return strings.TrimSpace(string(out))
}

func project(s *reviewServer) string {
	var path string
	if err := json.Unmarshal([]byte(s.folder), &path); err != nil {
		panic(err)
	}
	return path
}

// fakeGH puts a `gh` first on PATH that prints a warning, then its arguments as the
// last line. With a title of "fail" it fails with a URL that holds credentials.
func fakeGH(t *testing.T) {
	t.Helper()
	bin := t.TempDir()
	if runtime.GOOS == "windows" {
		script := "@echo off\r\nset a=\r\n:next\r\nif \"%~1\"==\"\" goto done\r\n" +
			"if \"%~1\"==\"fail\" goto fail\r\nset \"a=%a%[%~1]\"\r\nshift\r\ngoto next\r\n" +
			":fail\r\necho no access to https://user:fake-secret@example.invalid/x 1>&2\r\nexit /b 4\r\n" +
			":done\r\necho warning\r\necho https://example.invalid/%a%\r\n"
		must(t, os.WriteFile(filepath.Join(bin, "gh.cmd"), []byte(script), 0o600))
	} else {
		script := "#!/bin/sh\na=\nfor x in \"$@\"; do\n" +
			"if [ \"$x\" = fail ]; then echo no access to https://user:fake-secret@example.invalid/x >&2; exit 4; fi\n" +
			"a=\"$a[$x]\"\ndone\necho warning\necho \"https://example.invalid/$a\"\n"
		must(t, os.WriteFile(filepath.Join(bin, "gh"), []byte(script), 0o700))
	}
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))
}

func startReview(t *testing.T, tool string, since float64) *reviewServer {
	t.Helper()
	root := t.TempDir()
	folder, remote := filepath.Join(root, "project"), filepath.Join(root, "remote.git")
	must(t, os.MkdirAll(folder, 0o700))
	runGit(t, root, "init", "-q", "--bare", "remote.git")
	runGit(t, folder, "init", "-q", "-b", "main")
	for _, kv := range [][2]string{{"user.name", "t"}, {"user.email", "t@example.invalid"}, {"commit.gpgsign", "false"}} {
		runGit(t, folder, "config", kv[0], kv[1])
	}
	must(t, os.WriteFile(filepath.Join(folder, "greeting.txt"), []byte("hello\n"), 0o600))
	// More than Verify keeps, so its output is cut, in the middle of a character.
	must(t, os.WriteFile(filepath.Join(folder, "big.txt"), []byte("start"+strings.Repeat("é", 5000)+"x"), 0o600))
	runGit(t, folder, "add", ".")
	runGit(t, folder, "commit", "-q", "-m", "first")
	s := &reviewServer{remote: remote, first: runGit(t, folder, "rev-parse", "HEAD"), turnServer: &turnServer{
		appServer: startApp(t, tool, "api", "agents"), folder: jsonText(folder),
		norm: &dataNormalizer{known: map[string]bool{}, ids: map[string]string{}, since: since}}}
	ex := s.send(t, "POST", jsonBody("POST", "/api/projects", jsonText(map[string]any{"path": folder})))
	m := sessionIDPattern.FindStringSubmatch(ex.Body)
	if ex.Status != "201 Created" || m == nil {
		t.Fatalf("%s: adding the project answered %s %s", s.tool, ex.Status, ex.Body)
	}
	s.project = m[1]
	s.normalizeReview(t, ex)
	return s
}

// Steps.

func reviewState(name, sid string) reviewStep {
	return reviewStep{name: name, method: "GET", raw: req("GET", "/api/sessions/"+sid+"/review")}
}

func action(name, sid, status, body string) reviewStep {
	return reviewStep{name: name, method: "POST", status: status,
		raw: jsonBody("POST", "/api/sessions/"+sid+"/review", body)}
}

func newReviewSession(name, body string) reviewStep {
	return reviewStep{name: name, method: "POST", newSession: true, status: "201 Created",
		raw: jsonBody("POST", "/api/projects/{pid}/sessions", body)}
}

// after does something first.
func (st reviewStep) after(do func(t *testing.T, s *reviewServer)) reviewStep {
	st.do = do
	return st
}

func writeIn(i int, name, text string) func(*testing.T, *reviewServer) {
	return func(t *testing.T, s *reviewServer) {
		t.Helper()
		must(t, os.WriteFile(filepath.Join(s.worktrees[i], name), []byte(text), 0o600))
	}
}

func verifyCommand(command string) func(*testing.T, *reviewServer) {
	return func(t *testing.T, s *reviewServer) {
		t.Helper()
		text := jsonText(map[string]any{"pipeline": map[string]any{"verify_command": command}})
		must(t, os.WriteFile(filepath.Join(project(s), "orchestra.json"), []byte(text), 0o600))
	}
}

func inProject(args ...string) func(*testing.T, *reviewServer) {
	return func(t *testing.T, s *reviewServer) {
		t.Helper()
		runGit(t, project(s), args...)
	}
}

func reviewSteps() []reviewStep {
	const ok, bad, conflict, missing = "200 OK", "400 Bad Request", "409 Conflict", "404 Not Found"
	commit := func(msg string) string { return jsonText(map[string]any{"action": "commit", "message": msg}) }
	prompt := func(sid, text string) reviewStep {
		return reviewStep{method: "POST", raw: jsonBody("POST", "/api/sessions/"+sid+"/messages", jsonText(map[string]any{"prompt": text}))}
	}
	named := func(name string, st reviewStep) reviewStep { st.name = name; return st }
	list := func(name string) reviewStep {
		return reviewStep{name: name, method: "GET", raw: req("GET", "/api/projects/{pid}/sessions")}
	}
	verified := func(i, n int) reviewStep { return reviewStep{name: "verified", verified: n, verifiedSess: i} }
	slow := "sleep 5"
	if runtime.GOOS == "windows" {
		slow = "ping -n 6 127.0.0.1 >nul"
	}
	const discard, merge, verify = `{"action":"discard","confirm":true}`, `{"action":"merge"}`, `{"action":"verify"}`

	steps := []reviewStep{
		newReviewSession("plain session", `{}`),
		newReviewSession("isolated session", `{"isolated":true,"title":"Say <hi> & \"bye\""}`),
		reviewState("plain state", "{sid0}"),
		reviewState("fresh state", "{sid1}"),
		reviewState("unknown session state", "missing"),
		reviewState("bad UTF-8 session state", "%FF"),
		{name: "state HEAD", method: "HEAD", raw: req("HEAD", "/api/sessions/{sid1}/review")},
	}
	for _, body := range []string{`{}`, `{"action":null}`, `{"action":1}`, `{"action":"Commit"}`, `{"action":"explode"}`,
		`{"action":"merge","extra":1}`, `{"action":`, `["merge"]`} {
		steps = append(steps, action("bad body "+body, "{sid1}", bad, body))
	}
	for _, body := range []string{commit("m"), discard, merge, `{"action":"pr"}`} {
		steps = append(steps, action("plain "+body, "{sid0}", bad, body))
	}
	for _, body := range []string{commit("m"), discard, merge, `{"action":"pr"}`, verify, `{"action":"discard"}`, `{"action":"commit"}`} {
		steps = append(steps, action("missing session "+body, "missing", "", body))
	}
	for _, e := range [][2]string{{"none", `{"action":"commit"}`}, {"null", `{"action":"commit","message":null}`},
		{"number", `{"action":"commit","message":5}`}, {"empty", commit("")}, {"spaces", commit(" \u00a0\n")},
		{"long", commit(strings.Repeat("é", 2501))}} {
		steps = append(steps, action("commit message "+e[0], "{sid1}", bad, e[1]))
	}
	steps = append(steps,
		action("commit nothing", "{sid1}", conflict, commit("m")),
		action("merge nothing", "{sid1}", conflict, merge),
		action("pr without remote", "{sid1}", conflict, `{"action":"pr"}`),
		reviewState("dirty state", "{sid1}").after(func(t *testing.T, s *reviewServer) {
			writeIn(1, "greeting.txt", "changed\n")(t, s)
			writeIn(1, "new file.txt", "new\n")(t, s)
			runGit(t, project(s), "remote", "add", "origin", "../remote.git")
		}),
		action("merge uncommitted", "{sid1}", conflict, merge),
		action("pr uncommitted", "{sid1}", conflict, `{"action":"pr"}`),
		action("commit NUL", "{sid1}", conflict, `{"action":"commit","message":"a\u0000b"}`),
		action("commit", "{sid1}", ok, commit("  First line <a> & é\n\nsecond line")),
		reviewState("ahead state", "{sid1}"),

		// Pull requests, to the bare repository and the made-up gh. The remote was added,
		// and is changed below, after the session started: it goes ahead only when confirm
		// repeats what the question says.
		action("pr to a new address", "{sid1}", conflict, `{"action":"pr","title":"A title"}`),
		action("pr agreeing to anything", "{sid1}", conflict, `{"action":"pr","title":"A title","confirm":true}`),
		action("pr", "{sid1}", ok, `{"action":"pr","title":"A title","body":"Some text, 1 + 1.","confirm":"../remote.git"}`),
		action("pr null texts", "{sid1}", "", `{"action":"pr","title":null,"body":null}`),
		action("pr failing", "{sid1}", conflict, `{"action":"pr","title":"fail","body":"b"}`),
		// Each of these is changed back by the next step. None of the secrets may show.
		// (The title is needed: on Windows, cmd.exe would misread the session's own.)
		action("pr with another ssh command", "{sid1}", conflict, `{"action":"pr","confirm":"../remote.git"}`).after(
			inProject("config", "core.sshCommand", "ssh -i fake-secret")),
		action("pr that would open elsewhere", "{sid1}", conflict, `{"action":"pr"}`).after(func(t *testing.T, s *reviewServer) {
			runGit(t, project(s), "config", "--unset", "core.sshCommand")
			runGit(t, project(s), "remote", "add", "upstream", "https://me:fake-secret@example.invalid/x.git?token=fake-secret")
		}),
		action("pr to two addresses", "{sid1}", conflict, `{"action":"pr"}`).after(func(t *testing.T, s *reviewServer) {
			runGit(t, project(s), "remote", "remove", "upstream")
			runGit(t, project(s), "config", "--add", "remote.origin.pushurl", "../remote.git")
			runGit(t, project(s), "config", "--add", "remote.origin.pushurl", "ssh://trusted.invalid#@evil.invalid/x\u00e9")
		}),
		action("pr after changing it back", "{sid1}", ok, `{"action":"pr","title":"Again"}`).after(
			inProject("config", "--unset-all", "remote.origin.pushurl")),
		// A turn that changes settings the whole project shares ends with a notice.
		named("ask", prompt("{sid1}", "ask")),
		// Cancelled, not allowed: the end of an allowed turn races with the answer's event.
		reviewStep{name: "stop asking", method: "POST", raw: req("POST", "/api/sessions/{sid1}/cancel")}.after(func(t *testing.T, s *reviewServer) {
			s.waitAsked(t, 1)
			runGit(t, project(s), "config", "alias.x", "fake-secret")
			runGit(t, project(s), "config", "url.https://me:fake-secret@example.invalid/.insteadOf", "gh:")
			runGit(t, project(s), "config", "branch.main.description", "a routine note")
		}),
		action("pr NUL title", "{sid1}", conflict, `{"action":"pr","title":"a\u0000b","body":"b"}`),
		action("pr number title", "{sid1}", bad, `{"action":"pr","title":1}`),
		action("pr empty title", "{sid1}", bad, `{"action":"pr","title":" "}`),
		action("pr long body", "{sid1}", bad, jsonText(map[string]any{"action": "pr", "title": "t", "body": strings.Repeat("b", 20001)})),
		action("pr without its remote folder", "{sid1}", conflict, `{"action":"pr","title":"t","body":"b","confirm":"./nowhere.git"}`).after(
			inProject("remote", "set-url", "origin", "./nowhere.git")),
		// Agreed to, so the record holds the setting's fingerprint, which must be Go's. The
		// push itself still fails.
		action("pr agreeing to a setting", "{sid1}", conflict,
			`{"action":"pr","confirm":"./nowhere.git\u0000core.sshcommand cba6d6f3af47e74e"}`).after(
			inProject("config", "core.sshCommand", "ssh -i fake-secret")),
		action("pr other remote", "{sid1}", conflict, `{"action":"pr","title":"t","body":"b"}`).after(func(t *testing.T, s *reviewServer) {
			must(t, os.WriteFile(filepath.Join(project(s), "orchestra.json"), []byte(`{"git":{"remote":"up-stream"}}`), 0o600))
		}),

		// Verify: the command comes from the project folder.
		action("verify without command", "{sid1}", bad, verify),
		action("verify bad config", "{sid1}", bad, verify).after(func(t *testing.T, s *reviewServer) {
			must(t, os.WriteFile(filepath.Join(project(s), "orchestra.json"), []byte(`{"pipeline":`), 0o600))
		}),
		reviewState("bad config state", "{sid1}"),
		action("verify blank command", "{sid1}", bad, verify).after(verifyCommand("  ")),
		action("verify fails", "{sid1}", "202 Accepted", verify).after(verifyCommand("echo to stdout && echo to stderr 1>&2 && exit 3")),
		verified(1, 1),
		action("verify passes", "{sid1}", "202 Accepted", verify).after(verifyCommand("git show HEAD:greeting.txt")),
		verified(1, 2),
		action("verify long output", "{sid1}", "202 Accepted", verify).after(verifyCommand("git show HEAD:big.txt")),
		verified(1, 3),
		action("verify plain session", "{sid0}", "202 Accepted", verify).after(verifyCommand("git branch --show-current")),
		verified(0, 1),
		action("verify slowly", "{sid1}", "202 Accepted", verify).after(verifyCommand(slow)),
		action("verify while verifying", "{sid1}", conflict, verify),
		action("commit while verifying", "{sid1}", conflict, commit("m")),
		action("discard while verifying", "{sid1}", conflict, discard),
		named("message while verifying", prompt("{sid1}", "echo hi")),
		reviewStep{name: "confirm while verifying", method: "POST", status: conflict,
			raw: jsonBody("POST", "/api/sessions/{sid1}/cancel", `{"confirm_stopped":true}`)},
		list("sessions while verifying"),
		reviewState("state while verifying", "{sid1}"),
		verified(1, 4),

		// A turn and a review action keep each other out.
		named("wait", prompt("{sid1}", "wait")),
		action("commit while running", "{sid1}", conflict, commit("m")),
		action("verify while running", "{sid1}", conflict, verify),
		action("discard while running", "{sid1}", conflict, discard),
		reviewStep{name: "cancel", method: "POST", raw: req("POST", "/api/sessions/{sid1}/cancel")},

		// Merge.
		action("merge into uncommitted changes", "{sid1}", conflict, merge),
		action("merge without a branch", "{sid1}", conflict, merge).after(func(t *testing.T, s *reviewServer) {
			must(t, os.Remove(filepath.Join(project(s), "orchestra.json")))
			runGit(t, project(s), "checkout", "-q", "--detach")
		}),
		reviewState("state without a branch", "{sid1}"),
		newReviewSession("conflicting session", `{"isolated":true}`).after(inProject("checkout", "-q", "main")),
		action("commit a conflict", "{sid2}", ok, commit("conflict")).after(writeIn(2, "greeting.txt", "other\n")),
		action("merge", "{sid1}", ok, merge),
		reviewState("merged state", "{sid1}"),
		action("merge again", "{sid1}", conflict, merge),
		action("verify merged", "{sid1}", conflict, verify),
		action("discard merged", "{sid1}", conflict, discard),
		named("message after merge", prompt("{sid1}", "echo hi")),
		action("merge a conflict", "{sid2}", conflict, merge),
		reviewState("state after a conflict", "{sid2}"),
		action("discard unconfirmed", "{sid2}", bad, `{"action":"discard"}`),
		action("discard confirm text", "{sid2}", bad, `{"action":"discard","confirm":"true"}`),
		action("discard confirm number", "{sid2}", bad, `{"action":"discard","confirm":1}`),
		action("discard", "{sid2}", ok, discard),
		action("discard again", "{sid2}", conflict, discard),

		// Worktrees an agent changed.
		newReviewSession("nested session", `{"isolated":true}`),
		action("commit a nested repository", "{sid3}", conflict, commit("m")).after(func(t *testing.T, s *reviewServer) {
			dir := filepath.Join(s.worktrees[3], "inside")
			must(t, os.MkdirAll(dir, 0o700))
			runGit(t, dir, "init", "-q")
			runGit(t, dir, "-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "--allow-empty", "-m", "x")
		}),
		reviewState("state on another branch", "{sid3}").after(func(t *testing.T, s *reviewServer) {
			runGit(t, s.worktrees[3], "checkout", "-q", "-b", "elsewhere")
		}),
		action("commit on another branch", "{sid3}", conflict, commit("m")),
		action("merge on another branch", "{sid3}", conflict, merge),
		reviewState("state with a changed link", "{sid3}").after(func(t *testing.T, s *reviewServer) {
			os.Remove(filepath.Join(s.worktrees[3], ".git")) // Git for Windows marks it hidden
			writeIn(3, ".git", "gitdir: elsewhere\n")(t, s)
		}),
		action("commit with a changed link", "{sid3}", conflict, commit("m")),
		action("merge with a changed link", "{sid3}", conflict, merge),
		action("pr with a changed link", "{sid3}", conflict, `{"action":"pr"}`),
		action("discard with a changed link", "{sid3}", ok, discard),
		newReviewSession("missing session", `{"isolated":true}`),
		action("commit without the folder", "{sid4}", bad, commit("m")).after(func(t *testing.T, s *reviewServer) {
			must(t, os.RemoveAll(s.worktrees[4]))
		}),
		reviewState("state without the folder", "{sid4}"),
		list("sessions at the end"),
	)
	return steps
}

// needGit skips the test without git, and makes the test's git and both tools' git
// ignore the user's and the system's settings.
func needGit(t *testing.T) {
	t.Helper()
	if _, err := exec.LookPath("git"); err != nil {
		if os.Getenv("CI") != "" {
			t.Fatal("git is not on PATH")
		}
		t.Skip("git is not on PATH")
	}
	config := filepath.Join(t.TempDir(), "gitconfig")
	must(t, os.WriteFile(config, nil, 0o600))
	t.Setenv("GIT_CONFIG_GLOBAL", config)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
}

func TestAppReviewMatches(t *testing.T) {
	needGit(t)
	refTool, candTool := appTools(t)
	fakeGH(t)
	since := float64(time.Now().UnixNano()) / 1e9
	ref, cand := startReview(t, refTool, since), startReview(t, candTool, since)
	for _, st := range reviewSteps() {
		want, got := ref.run(t, st), cand.run(t, st)
		if diff := compareExchange(want, got); diff != "" {
			t.Errorf("%s: %s", st.name, diff)
			if os.Getenv(stopAtFirstEnv) == "1" {
				return
			}
		}
		if st.status != "" && want.Status != st.status {
			t.Errorf("%s: the reference answered %s, not %s: %s", st.name, want.Status, st.status, want.Body)
		}
		if os.Getenv("PARITY_SHOW_TEXT") == "1" {
			t.Logf("%s: %s %s", st.name, want.Status, want.Body)
		}
	}
	for i := range ref.sessions {
		want, got := ref.reviewJournal(t, i), cand.reviewJournal(t, i)
		if want != got {
			t.Errorf("journal of session %d: %s", i, firstDifference(want, got))
		}
		if i == 1 {
			for _, part := range []string{"review.committed", "review.pr", "review.merged", "verify.started", `"ok": false`, "[earlier output cut]",
				`"git_settings": ["alias.x", "url.https://example.invalid/.insteadof"]`} {
				if !strings.Contains(want, part) {
					t.Errorf("the reference journal has no %s:\n%s", part, want)
				}
			}
		}
	}
	// What is left on disk: the projects, their branches and what was pushed.
	left := func(s *reviewServer) string {
		dir := project(s)
		files, err := os.ReadFile(filepath.Join(dir, "greeting.txt"))
		must(t, err)
		var folders []string
		for _, wt := range s.worktrees[1:] {
			_, err := os.Lstat(wt)
			folders = append(folders, strconv.FormatBool(err == nil))
		}
		return s.hide(strings.Join([]string{string(files), strings.Join(folders, " "),
			runGit(t, dir, "log", "--format=%s %an %P|", "--name-status", "-1", "main^2"),
			runGit(t, dir, "log", "--format=%B", "main"),
			runGit(t, dir, "for-each-ref", "--format=%(refname)"),
			runGit(t, dir, "status", "--porcelain"),
			runGit(t, s.remote, "for-each-ref", "--format=%(refname)"),
			s.fakeIDs(s.pushAddresses(t)),
		}, "\n---\n"))
	}
	if want, got := left(ref), left(cand); want != got {
		t.Errorf("the folders differ: %s", firstDifference(want, got))
	} else if !strings.Contains(want, "changed\n") || !strings.Contains(want, "refs/heads/orchestra/{id}") {
		t.Errorf("the reference merged or pushed nothing:\n%s", want)
	} else if !strings.Contains(want, `"push": "./nowhere.git"`) || !strings.Contains(want, `"core.sshcommand": "cba6d6f3af47e74e"`) || strings.Contains(want, "secret") {
		t.Errorf("the reference recorded no push address, or a secret:\n%s", want)
	}
}

// pushAddresses is the record of where the projects push, which both programs keep in the
// same file of the data folder.
func (s *reviewServer) pushAddresses(t *testing.T) string {
	t.Helper()
	data, err := os.ReadFile(filepath.Join(s.data, "push-addresses.json"))
	must(t, err)
	return string(data)
}

func (s *reviewServer) fakeIDs(text string) string {
	return strings.ReplaceAll(text, s.project, "{pid}")
}

// brokenReviewTools are mistakes a Rust port of the review actions could make.
var brokenReviewTools = []broken{
	{"discard takes any confirm", "internal/app/review.go", "if confirm != true {", "if confirm == nil {"},
	{"a merge leaves uncommitted work behind", "internal/app/review.go",
		"if changed, err := changedPaths(repo.git); err != nil || len(changed) > 0 {\n\t\treturn fail(",
		"if changed, err := changedPaths(repo.git); err != nil || len(changed) < 0 {\n\t\treturn fail("},
	{"a failed merge is not aborted", "internal/app/review.go",
		"pgit(gitWriteTimeout, \"merge\", \"--abort\")\n", ""},
	{"a nested repository is committed", "internal/app/review.go", "if len(nested) > 0 {", "if len(nested) > 99 {"},
	{"a merge is fast-forwarded", "internal/app/review.go", `"merge", "--no-ff", "--no-edit"`, `"merge", "--no-edit"`},
	{"a review action doesn't hold its folder", "internal/app/review.go",
		"m.holds[sid] = resolved\n", "_ = resolved\n"},
	{"verify reads the worktree's command", "internal/app/review.go",
		"cfg, err := config.Load(project.Path)\n\tif err != nil {\n\t\treturn nil, requestErr(\"orchestra.json",
		"project.Path, _ = m.folderOf(session)\n\tcfg, err := config.Load(project.Path)\n\tif err != nil {\n\t\treturn nil, requestErr(\"orchestra.json"},
	{"verify keeps the start of the output", "internal/app/review.go",
		"output[len(output)-verifyOutputBytes:]", "output[:verifyOutputBytes]"},
	{"gh errors show credentials", "internal/app/review.go",
		`gitsync.HideCredentials(lastLine(decodeReplace(stderr.buf)))`,
		`lastLine(decodeReplace(stderr.buf)) + gitsync.HideCredentials("")`},
	{"a pull request goes anywhere", "internal/app/gitsettings.go", `if changes == "" {`, `if changes != "-" {`},
	{"changed Git settings are not reported", "internal/app/sessions.go", "	reportGitSettings()\n", "	_ = reportGitSettings\n"},
}

// The review test must notice a candidate tool with each of these mistakes (see
// TestTurnTestsCatchBrokenTools).
func TestReviewTestsCatchBrokenTools(t *testing.T) {
	catchBrokenApps(t, "TestAppReviewMatches", "app_review_test.go", brokenReviewTools)
}

// catchBrokenApps runs the comparison test named test, which is in file, with each
// broken app tool as the candidate, and fails for one it doesn't notice. The broken
// tools run at the same time (as many as `go test -parallel` allows): each test run has
// its own folders and ports, and CI's time for this package is limited.
func catchBrokenApps(t *testing.T, test, file string, tools []broken) {
	t.Helper()
	skipWithoutOwnBuild(t)
	if os.Getenv(candidateAppEnv) != "" {
		t.Skip("broken app tools come from this checkout, so they are only compared with its own")
	}
	// This test program itself: `go test` would link it again for every tool.
	self, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	run := func(candidate string) ([]byte, error) {
		cmd := exec.Command(self, "-test.count=1", "-test.timeout=10m", "-test.run", "^"+test+"$")
		cmd.Env = append(os.Environ(), candidateAppEnv+"="+candidate, stopAtFirstEnv+"=1")
		return cmd.CombinedOutput()
	}
	good := filepath.Join(t.TempDir(), exeName("good"))
	if err := buildAppTool(good); err != nil {
		t.Fatal(err)
	}
	if out, err := run(good); err != nil {
		t.Fatalf("%s fails even with an unbroken tool: %v%s", test, err, out)
	}
	for _, b := range tools {
		t.Run(b.name, func(t *testing.T) {
			t.Parallel()
			bad := buildBrokenWith(t, b, buildAppTool)
			out, err := run(bad)
			if err == nil {
				t.Fatalf("NOT CAUGHT: %s passed with this mistake\n%s", test, out)
			}
			if !strings.Contains(string(out), "--- FAIL: Test") || !strings.Contains(firstFailure(string(out)), file+":") {
				t.Fatalf("%s did not run properly:\n%s", test, out)
			}
			t.Logf("caught: %s", firstFailure(string(out)))
		})
	}
}
