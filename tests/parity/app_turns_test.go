package parity

import (
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
	"time"
)

// The turn routes (PR 3C-4): send a message, cancel a turn and answer a permission
// request. Both tools run in "agents" mode, so every session gets the same made-up
// agent (scriptedPlayer in apptool, Scripted in app_tool.rs): it answers a prompt by
// its first word ("echo <text>", "ask", "wait", "fail", "silent"). Each server gets
// the same requests in the same order; after each turn the test waits until the
// session is no longer running, then compares the session list and, at the end, each
// session's journal.
//
// Normalised as in app_data_test.go: new ids become {new-N} and the servers' own times
// become {now}. In a journal, "timestamp" values become {ts}.

// turnSettleLimit is the longest a scripted turn may take to end.
const turnSettleLimit = 20 * time.Second

var (
	sessionIDPattern = regexp.MustCompile(`"id":"([0-9a-f]{32})"`)
	tsPattern        = regexp.MustCompile(`"timestamp": -?[0-9][0-9.eE+-]*`)
)

// turnServer is one tool with its own project and the ids it made.
type turnServer struct {
	*appServer
	norm     *dataNormalizer
	project  string
	folder   string   // the project folder's path as a JSON string, quotes included
	sessions []string // in the order they were made
}

// fillIDs puts the server's own ids in: {pid}, and {sid0}, {sid1}, ... for its
// sessions.
func (s *turnServer) fillIDs(template string) string {
	template = strings.ReplaceAll(template, "{pid}", s.project)
	for i := len(s.sessions) - 1; i >= 0; i-- {
		template = strings.ReplaceAll(template, fmt.Sprintf("{sid%d}", i), s.sessions[i])
	}
	return template
}

// exchange sends one request. For a step that makes a session, the new id is kept.
func (s *turnServer) exchange(t *testing.T, tc turnCase) appExchange {
	t.Helper()
	ex := s.send(t, tc.method, s.fillIDs(tc.raw))
	if tc.newSession {
		m := sessionIDPattern.FindStringSubmatch(ex.Body)
		if ex.Status != "201 Created" || m == nil {
			t.Fatalf("%s: %s answered %s %s", s.tool, tc.name, ex.Status, ex.Body)
		}
		s.sessions = append(s.sessions, m[1])
	}
	return s.normalize(t, ex)
}

// normalize hides the project folder, then the ids and times.
func (s *turnServer) normalize(t *testing.T, ex appExchange) appExchange {
	t.Helper()
	if body := strings.ReplaceAll(ex.Body, s.folder, `"{folder}"`); body != ex.Body {
		ex = s.norm.apply(t, ex) // checks Content-Length against the raw body first
		ex.Body = strings.ReplaceAll(ex.Body, s.folder, `"{folder}"`)
		return ex
	}
	return s.norm.apply(t, ex)
}

// activeStatus matches a session whose turn has not ended yet.
var activeStatus = regexp.MustCompile(`"status":"(running|waiting_permission|cancelling)"`)

// settle waits until no session of the project has an active turn and returns the
// normalised session list. A list that still shows one after turnSettleLimit is
// returned as it is, and the comparison reports it.
//
// Manager.run saves the final status shortly before it counts the turn as ended, and
// until then a new message is still refused with 409, in Go as in Rust. The list can't
// show that moment, but cancel waits for it. By then cancel changes nothing: the turn
// no longer takes a cancel once its status is saved.
func (s *turnServer) settle(t *testing.T) appExchange {
	t.Helper()
	deadline := time.Now().Add(turnSettleLimit)
	for {
		ex := s.send(t, "GET", req("GET", "/api/projects/"+s.project+"/sessions"))
		if time.Now().After(deadline) {
			return s.normalize(t, ex)
		}
		if !activeStatus.MatchString(ex.Body) {
			break
		}
		time.Sleep(20 * time.Millisecond)
	}
	for i, sid := range s.sessions {
		if ex := s.send(t, "POST", req("POST", "/api/sessions/"+sid+"/cancel")); ex.Status != "200 OK" {
			t.Errorf("%s: waiting for the turn of session %d to end answered %s %s", s.tool, i, ex.Status, ex.Body)
		}
	}
	return s.normalize(t, s.send(t, "GET", req("GET", "/api/projects/"+s.project+"/sessions")))
}

var journalSeq = regexp.MustCompile(`, "seq": ([0-9]+)`)

// canonicalJournal checks that the seq numbers count 1, 2, 3, ... and removes them,
// then moves each permission.answered event to just after the permission.requested
// before it. Manager.Answer journals permission.answered only after the agent has its
// answer, so the agent's next events can come before or after it, in Go as in Rust
// (sessions.go, Answer): that order is a race, not behaviour.
func canonicalJournal(t *testing.T, tool, journal string) []string {
	t.Helper()
	var out []string
	asked := -1
	for j, line := range strings.Split(journal, "\n") {
		m := journalSeq.FindStringSubmatch(line)
		if m == nil || m[1] != fmt.Sprint(j+1) {
			t.Errorf("%s: journal event %d has the wrong seq: %s", tool, j+1, line)
		} else {
			line = strings.Replace(line, m[0], "", 1)
		}
		switch {
		case strings.HasPrefix(line, `{"type": "permission.answered"`) && asked >= 0:
			out = append(out[:asked+1], append([]string{line}, out[asked+1:]...)...)
			asked = -1
			continue
		case strings.HasPrefix(line, `{"type": "permission.requested"`):
			asked = len(out)
		}
		out = append(out, line)
	}
	return out
}

// journal is the session's stored events, normalised, one per line.
func (s *turnServer) journal(t *testing.T, i int) string {
	t.Helper()
	line := s.command(t, "journal "+s.sessions[i])
	text, ok := strings.CutPrefix(line, "journal ")
	if !ok {
		t.Fatalf("%s: journal answered %q", s.tool, line)
	}
	text = tsPattern.ReplaceAllString(text, `"timestamp": {ts}`)
	return s.normalize(t, appExchange{Body: strings.ReplaceAll(text, "\t", "\n")}).Body
}

// turnCase is one step: a request, or "settle" (wait, then compare the session list).
type turnCase struct {
	name, method, raw  string
	settle, newSession bool
}

func step(name, method, raw string) turnCase { return turnCase{name: name, method: method, raw: raw} }
func settled(name string) turnCase           { return turnCase{name: name, settle: true} }

// makeSession is a step that creates a session; its id becomes {sidN}.
func makeSession(name, body string) turnCase {
	tc := step(name, "POST", jsonBody("POST", "/api/projects/{pid}/sessions", body))
	tc.newSession = true
	return tc
}

func turnCases() []turnCase {
	msg := "/api/sessions/{sid0}/messages"
	cancel := "/api/sessions/{sid0}/cancel"
	perm := "/api/sessions/{sid0}/permissions/"
	prompt := func(p string) string { return jsonText(map[string]any{"prompt": p}) }
	cases := []turnCase{
		makeSession("session", `{"player":"codex"}`),
	}
	for _, e := range []struct{ name, body string }{
		{"no prompt", `{}`},
		{"null prompt", `{"prompt":null}`},
		{"number prompt", `{"prompt":5}`},
		{"empty prompt", `{"prompt":""}`},
		{"space prompt", `{"prompt":"   "}`},
		{"long prompt", jsonText(map[string]any{"prompt": strings.Repeat("p", 100001)})},
		{"extra field", `{"prompt":"echo hi","x":1}`},
		{"bad JSON", `{"prompt":`},
		{"list body", `["echo"]`},
		{"images text", `{"prompt":"echo hi","images":"x"}`},
		{"images bad item", `{"prompt":"echo hi","images":[{"data":"x"}]}`},
	} {
		cases = append(cases, step("message "+e.name, "POST", jsonBody("POST", msg, e.body)))
		if e.name == "long prompt" {
			// 100001 bytes is under the 262144-byte limit, so this starts a turn. Wait for
			// it: the image checks below come after the busy check, so a turn still
			// running on one server would answer 409 there and 400 on the other.
			cases = append(cases, settled("after long prompt"))
		}
	}
	cases = append(cases,
		step("message text body", "POST", reqBody("POST", msg, prompt("echo hi"), "Content-Type: text/plain")),
		step("message missing session", "POST", jsonBody("POST", "/api/sessions/missing/messages", prompt("echo hi"))),
		step("message bad UTF-8 session", "POST", jsonBody("POST", "/api/sessions/%FF/messages", prompt("echo hi"))),
		step("message GET", "GET", req("GET", msg)),
		step("cancel idle", "POST", req("POST", cancel)),
		step("cancel idle confirm", "POST", jsonBody("POST", cancel, `{"confirm_stopped":true}`)),
		step("cancel confirm text", "POST", jsonBody("POST", cancel, `{"confirm_stopped":"yes"}`)),
		step("cancel extra field", "POST", jsonBody("POST", cancel, `{"x":1}`)),
		step("cancel missing session", "POST", req("POST", "/api/sessions/missing/cancel")),
		step("cancel GET", "GET", req("GET", cancel)),
		step("permission idle", "POST", jsonBody("POST", perm+"req-1", `{"allow":true}`)),
		step("permission allow text", "POST", jsonBody("POST", perm+"req-1", `{"allow":"yes"}`)),
		step("permission no allow", "POST", jsonBody("POST", perm+"req-1", `{}`)),
		step("permission missing session", "POST", jsonBody("POST", "/api/sessions/missing/permissions/req-1", `{"allow":true}`)),
		step("permission GET", "GET", req("GET", perm+"req-1")),

		step("echo", "POST", jsonBody("POST", msg, prompt("echo  Hello, world!\nsecond line"))),
		settled("after echo"),
		step("ask", "POST", jsonBody("POST", msg, prompt("ask"))),
		step("message while asking", "POST", jsonBody("POST", msg, prompt("echo busy"))),
		step("images while asking", "POST", jsonBody("POST", msg, `{"prompt":"echo","images":[]}`)),
		step("permission wrong id", "POST", jsonBody("POST", perm+"req-2", `{"allow":true}`)),
		step("permission allow", "POST", jsonBody("POST", perm+"req-1", `{"allow":true}`)),
		settled("after allow"),
		step("permission again", "POST", jsonBody("POST", perm+"req-1", `{"allow":false}`)),
		step("ask to deny", "POST", jsonBody("POST", msg, prompt("ask"))),
		step("permission deny", "POST", jsonBody("POST", perm+"req-1", `{"allow":false}`)),
		settled("after deny"),
		step("wait", "POST", jsonBody("POST", msg, prompt("wait"))),
		step("cancel wait", "POST", req("POST", cancel)),
		settled("after cancel"),
		step("fail", "POST", jsonBody("POST", msg, prompt("fail"))),
		settled("after fail"),
		step("silent", "POST", jsonBody("POST", msg, prompt("silent"))),
		settled("after silent"),
		step("ask then cancel", "POST", jsonBody("POST", msg, prompt("ask"))),
		step("cancel ask", "POST", jsonBody("POST", cancel, `{"confirm_stopped":false}`)),
		settled("after cancelled ask"),
		step("other", "POST", jsonBody("POST", msg, prompt("hello there"))),
		settled("after other"),
		makeSession("second session", `{"title":"kept"}`),
		step("second echo", "POST", jsonBody("POST", "/api/sessions/{sid1}/messages", prompt("echo two"))),
		settled("after second echo"),
	)
	return cases
}

func TestAppTurnsMatch(t *testing.T) {
	refTool, candTool := appTools(t)
	since := float64(time.Now().UnixNano()) / 1e9
	// Each server gets its own project folder: a session holds its project's writer
	// lock while a turn runs. The folder's path becomes {folder}.
	start := func(tool string) *turnServer {
		folder := filepath.Join(t.TempDir(), "project")
		must(t, os.MkdirAll(folder, 0o700))
		s := &turnServer{appServer: startApp(t, tool, "api", "agents"), folder: jsonText(folder),
			norm: &dataNormalizer{known: map[string]bool{}, ids: map[string]string{}, since: since}}
		ex := s.send(t, "POST", jsonBody("POST", "/api/projects", jsonText(map[string]any{"path": folder})))
		m := sessionIDPattern.FindStringSubmatch(ex.Body)
		if ex.Status != "201 Created" || m == nil {
			t.Fatalf("%s: adding the project answered %s %s", s.tool, ex.Status, ex.Body)
		}
		s.project = m[1]
		s.normalize(t, ex) // the project id becomes {new-1} on both
		return s
	}
	ref, cand := start(refTool), start(candTool)
	sanity := map[string]string{
		"session":              "201 Created",
		"message no prompt":    "400 Bad Request",
		"cancel idle":          "200 OK",
		"permission idle":      "409 Conflict",
		"echo":                 "202 Accepted",
		"message while asking": "409 Conflict",
		"permission wrong id":  "409 Conflict",
		"permission allow":     "200 OK",
		"cancel wait":          "200 OK",
	}
	sawSettled := map[string]bool{}
	for _, tc := range turnCases() {
		var want, got appExchange
		if tc.settle {
			want, got = ref.settle(t), cand.settle(t)
			sawSettled[tc.name] = !activeStatus.MatchString(want.Body)
		} else {
			want, got = ref.exchange(t, tc), cand.exchange(t, tc)
		}
		if diff := compareExchange(want, got); diff != "" {
			t.Errorf("%s: %s", tc.name, diff)
		}
		if status, ok := sanity[tc.name]; ok && want.Status != status {
			t.Errorf("%s: the reference answered %s, not %s: %s", tc.name, want.Status, status, want.Body)
		}
	}
	for name, ok := range sawSettled {
		if !ok {
			t.Errorf("%s: the reference still had a running session", name)
		}
	}
	for i := range ref.sessions {
		if i >= len(cand.sessions) {
			t.Fatalf("the candidate made %d sessions, the reference %d", len(cand.sessions), len(ref.sessions))
		}
		want, got := ref.journal(t, i), cand.journal(t, i)
		wantLines, gotLines := canonicalJournal(t, ref.tool, want), canonicalJournal(t, cand.tool, got)
		for j := 0; j < len(wantLines) || j < len(gotLines); j++ {
			var w, g string
			if j < len(wantLines) {
				w = wantLines[j]
			}
			if j < len(gotLines) {
				g = gotLines[j]
			}
			if w != g {
				t.Errorf("journal of session %d, event %d: %s", i, j+1, firstDifference(w, g))
			}
		}
		if i == 0 {
			for _, part := range []string{`"text": "allowed"`, `"text": "denied"`, "scripted failure", "Hello, world!"} {
				if !strings.Contains(want, part) {
					t.Errorf("the reference journal has no %s:\n%s", part, want)
				}
			}
		}
	}
	if len(ref.sessions) != 2 {
		t.Errorf("the reference made %d sessions, want 2", len(ref.sessions))
	}
}

// brokenTurnTools are mistakes a Rust port of the turn routes could make. Each changes
// the Go code of the candidate tool only; the reference stays unbroken.
var brokenTurnTools = []broken{
	{"a message is answered with 200", "internal/app/server.go",
		`writeJSON(w, 202, orderedObject{{"session_id", sid}, {"status", "running"}})`,
		`writeJSON(w, 200, orderedObject{{"session_id", sid}, {"status", "running"}})`},
	{"the title is not taken from the prompt", "internal/app/server.go",
		`if session.Title == "New session" {`, `if session.Title == "-" {`},
	{"a busy session takes a second turn", "internal/app/sessions.go",
		"if t != nil && t.running() {\n\t\treturn 0, conflictErr(\"A turn is already running in this session\")",
		"if t != nil && t.running() && false {\n\t\treturn 0, conflictErr(\"A turn is already running in this session\")"},
	{"an answer is not journalled", "internal/app/sessions.go",
		`"type": "permission.answered", "request_id": rid`, `"type": "permission.answered-", "request_id": rid`},
	{"a cancelled turn ends idle", "internal/app/sessions.go",
		"case cancelled:\n\t\tstatus = \"cancelled\"", "case cancelled:\n\t\tstatus = \"idle\""},
	{"a failed turn is not reported", "internal/app/sessions.go",
		`m.publishQuiet(sid, players.ErrorEvent("Turn failed: "+sendErr.Error()).ToMap())`,
		`m.publishQuiet(sid, players.ErrorEvent("Turn failed").ToMap())`},
}

// The turn tests must notice a candidate tool with each of these mistakes. They run in a
// separate `go test`, because a test cannot expect another test in its run to fail.
func TestTurnTestsCatchBrokenTools(t *testing.T) {
	skipWithoutOwnBuild(t)
	if os.Getenv(candidateAppEnv) != "" {
		t.Skip("broken app tools come from this checkout, so they are only compared with its own")
	}
	good := filepath.Join(t.TempDir(), exeName("good"))
	if err := buildAppTool(good); err != nil {
		t.Fatal(err)
	}
	if out, err := turnTestRun(good); err != nil {
		t.Fatalf("the turn tests fail even with an unbroken tool: %v%s", err, out)
	}
	for _, b := range brokenTurnTools {
		t.Run(b.name, func(t *testing.T) {
			bad := buildBrokenWith(t, b, buildAppTool)
			out, err := turnTestRun(bad)
			if err == nil {
				t.Fatalf("NOT CAUGHT: the turn tests passed with this mistake\n%s", out)
			}
			if !strings.Contains(string(out), "--- FAIL: Test") || !strings.Contains(firstFailure(string(out)), "app_turns_test.go:") {
				t.Fatalf("the turn tests did not run properly:\n%s", out)
			}
			t.Logf("caught: %s", firstFailure(string(out)))
		})
	}
}

func turnTestRun(candidate string) ([]byte, error) {
	cmd := exec.Command("go", "test", "-count=1", "-run", "^TestAppTurnsMatch$", ".")
	cmd.Env = append(os.Environ(), candidateAppEnv+"="+candidate)
	return cmd.CombinedOutput()
}
