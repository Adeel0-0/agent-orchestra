package parity

import (
	"database/sql"
	"encoding/json"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"testing"
	"time"

	_ "modernc.org/sqlite"
)

// Runs (PR 3D-3): races and relays, over HTTP. Both tools run in "agents" mode; each
// agent's model is its script (see scriptedPlayer in apptool). After each run the test
// compares the run, the journals of all its sessions (which hold the prompts the relay
// wrote), and at the end the project folder, its branches, .orchestra/events.jsonl and
// the rows in the runs table.
//
// Normalised as in app_review_test.go, and {now} for a run's times (checked to lie in
// the test), and the order of the "verify" object, which is sorted by random session
// ids. ({seconds} in a message also covers its closing quote.)

const runLimit = 60 * time.Second

var (
	runTimes  = regexp.MustCompile(`"(created|updated|timestamp)": ?([0-9][0-9.eE+-]*)`)
	runVerify = regexp.MustCompile(`"verify":\{("[^"]*":\{"ok":(?:true|false),"message":"(?:[^"\\]|\\.)*?(?:"|\{seconds\})\},?)*\}`)
	runResult = regexp.MustCompile(`"[^"]*":\{"ok":(?:true|false),"message":"(?:[^"\\]|\\.)*?(?:"|\{seconds\})\}`)
	busEvent  = regexp.MustCompile(`evt_[0-9a-f]+`)
)

// runServer is one tool with its project and the last run it started.
type runServer struct {
	*reviewServer
	run     string
	members []string // the last run's sessions
}

type runView struct {
	ID     string
	Status string
	State  struct {
		Members []struct {
			SessionID string `json:"session_id"`
			Worktree  string
		}
	}
	Members []struct {
		SessionID string `json:"session_id"`
		Worktree  string
	}
}

// fill puts the server's ids in a request and corrects its Content-Length.
func (s *runServer) fill(raw string) string {
	text := strings.ReplaceAll(raw, "{run}", s.run)
	for i := len(s.members) - 1; i >= 0; i-- {
		text = strings.ReplaceAll(text, "{m"+strconv.Itoa(i)+"}", s.members[i])
	}
	text = s.fillIDs(text)
	_, before, _ := strings.Cut(raw, "\r\n\r\n")
	_, after, _ := strings.Cut(text, "\r\n\r\n")
	return strings.Replace(text, "Content-Length: "+strconv.Itoa(len(before))+"\r\n",
		"Content-Length: "+strconv.Itoa(len(after))+"\r\n", 1)
}

func (s *runServer) hideRun(t *testing.T, text string) string {
	t.Helper()
	now := float64(time.Now().Add(time.Minute).UnixNano()) / 1e9
	text = runTimes.ReplaceAllStringFunc(s.hide(text), func(m string) string {
		parts := runTimes.FindStringSubmatch(m)
		if v, err := strconv.ParseFloat(parts[2], 64); err != nil || v < s.norm.since || v > now {
			return m
		}
		return `"` + parts[1] + `":"{now}"`
	})
	return runVerify.ReplaceAllStringFunc(text, func(m string) string {
		results := runResult.FindAllString(m, -1)
		sort.Strings(results)
		return `"verify":{` + strings.Join(results, ",") + `}`
	})
}

// request sends one request and normalises the answer. The last run's sessions are
// read from every answer that is a run, so a fallback's session is known too.
func (s *runServer) request(t *testing.T, method, raw string) appExchange {
	t.Helper()
	ex := s.send(t, method, s.fill(raw))
	s.learn(ex.Body)
	ex = s.normalizeReview(t, ex)
	ex.Body = s.hideRun(t, ex.Body)
	return ex
}

func (s *runServer) learn(body string) runView {
	var run runView
	if err := json.Unmarshal([]byte(body), &run); err != nil {
		return run
	}
	members := append(run.Members, run.State.Members...)
	if run.ID == "" || len(members) == 0 {
		return run
	}
	s.run, s.members, s.worktrees = run.ID, nil, nil
	for _, m := range members {
		s.members = append(s.members, m.SessionID)
		s.worktrees = append(s.worktrees, m.Worktree)
	}
	return run
}

// waitRun waits until the last run has ended, or its sessions all have the status.
func (s *runServer) waitRun(t *testing.T, status string) {
	t.Helper()
	deadline := time.Now().Add(runLimit)
	for {
		if status == "" {
			if run := s.learn(s.send(t, "GET", s.fill(req("GET", "/api/runs/{run}"))).Body); run.Status != "running" {
				return
			}
		} else {
			list := s.send(t, "GET", s.fill(req("GET", "/api/projects/{pid}/sessions"))).Body
			if strings.Count(list, `"status":"`+status+`"`) == len(s.members) {
				return
			}
		}
		if time.Now().After(deadline) {
			t.Fatalf("%s: the run did not get to %q within %s", s.tool, status, runLimit)
		}
		time.Sleep(20 * time.Millisecond)
	}
}

// journals is what the last run's sessions stored, normalised.
func (s *runServer) journals(t *testing.T) string {
	t.Helper()
	var out []string
	for i, sid := range s.members {
		text, ok := strings.CutPrefix(s.command(t, "journal "+sid), "journal ")
		if !ok {
			t.Fatalf("%s: no journal for member %d", s.tool, i)
		}
		text = tsPattern.ReplaceAllString(text, `"timestamp": {ts}`)
		body := s.normalizeReview(t, appExchange{Body: strings.ReplaceAll(text, "\t", "\n")}).Body
		if body != "" { // a fallback or reviewer that never started
			out = append(out, canonicalJournal(t, s.tool, s.hideRun(t, body))...)
		}
		out = append(out, "--")
	}
	return strings.Join(out, "\n")
}

// runStep is one step: something done to the folders, then one of a request, waiting
// for the run (ended) or for its sessions (waitFor).
type runStep struct {
	name        string
	do          func(t *testing.T, s *reviewServer)
	method, raw string
	status      string
	// ended waits for the end of the run and compares it and its journals. The
	// reference's run and journals must contain each of these texts.
	ended   []string
	waitFor string
}

// agentSpec is one agent: a player, its script, and its fallbacks.
func agentSpec(player, script string, fallback ...map[string]any) map[string]any {
	spec := map[string]any{"player": player, "model": "script " + script}
	if len(fallback) > 0 {
		spec["fallback"] = fallback
	}
	return spec
}

func runSteps() []runStep {
	const ok, created, bad, conflict, missing = "200 OK", "201 Created", "400 Bad Request", "409 Conflict", "404 Not Found"
	get := func(name, status, target string) runStep {
		return runStep{name: name, method: "GET", status: status, raw: req("GET", target)}
	}
	post := func(name, status, target, body string) runStep {
		return runStep{name: name, method: "POST", status: status, raw: jsonBody("POST", target, body)}
	}
	start := func(name, status, body string) runStep {
		return post(name, status, "/api/projects/{pid}/runs", body)
	}
	relay := func(name, prompt string, rounds any, implementer, reviewer map[string]any) runStep {
		return start(name, created, jsonText(map[string]any{"kind": "relay", "prompt": prompt, "max_rounds": rounds,
			"implementer": implementer, "reviewer": reviewer}))
	}
	race := func(name, prompt string, entrants ...map[string]any) runStep {
		return start(name, created, jsonText(map[string]any{"kind": "race", "prompt": prompt, "entrants": entrants}))
	}
	ended := func(name string, parts ...string) runStep { return runStep{name: name, ended: parts} }
	keep := func(name, status, body string) runStep { return post(name, status, "/api/runs/{run}/keep", body) }
	cancel := func(name, status, id string) runStep {
		return runStep{name: name, method: "POST", status: status, raw: req("POST", "/api/runs/"+id+"/cancel")}
	}
	answer := func(i int) runStep {
		return post("answer "+strconv.Itoa(i), ok, "/api/sessions/{m"+strconv.Itoa(i)+"}/permissions/req-1", `{"allow":true}`)
	}
	with := func(st runStep, do func(t *testing.T, s *reviewServer)) runStep { st.do = do; return st }
	two := []any{map[string]any{"player": "codex"}, map[string]any{"player": "claude"}}

	steps := []runStep{
		get("no runs", ok, "/api/projects/{pid}/runs"),
		get("runs of an unknown project", missing, "/api/projects/missing/runs"),
		get("runs of a bad id", missing, "/api/projects/%FF/runs"),
		get("unknown run", missing, "/api/runs/missing"),
		{name: "unknown run HEAD", method: "HEAD", raw: req("HEAD", "/api/runs/missing")},
		cancel("cancel an unknown run", missing, "missing"),
		post("keep in an unknown run", missing, "/api/runs/missing/keep", `{"session_id":"x"}`),
		post("keep without a session", bad, "/api/runs/missing/keep", `{}`),
		post("keep an extra field", bad, "/api/runs/missing/keep", `{"session_id":"x","y":1}`),
		post("start in an unknown project", missing, "/api/projects/missing/runs", jsonText(map[string]any{"kind": "race", "prompt": "x", "entrants": two})),
		post("bad start in an unknown project", bad, "/api/projects/missing/runs", `{"kind":"race","prompt":"x"}`),
		start("unknown player", bad, jsonText(map[string]any{"kind": "race", "prompt": "x", "entrants": []any{two[0], map[string]any{"player": "nobody"}}})),
		start("unknown reviewer", bad, jsonText(map[string]any{"kind": "relay", "prompt": "x", "implementer": two[0], "reviewer": map[string]any{"player": "nobody"}})),
		start("openrouter without a model", bad, jsonText(map[string]any{"kind": "race", "prompt": "x", "entrants": []any{two[0], map[string]any{"player": "openrouter"}}})),
	}
	one := `{"player":"codex"}`
	for _, body := range []string{`{`, `[]`, `{}`, `{"kind":"race","prompt":"x","entrants":[],"y":1}`,
		`{"kind":"dance","prompt":"x"}`, `{"kind":1,"prompt":"x"}`, `{"kind":"race","prompt":"  "}`,
		`{"kind":"race","prompt":5}`, `{"kind":"race","prompt":"x"}`, `{"kind":"race","prompt":"x","entrants":{}}`,
		`{"kind":"race","prompt":"x","entrants":[` + one + `]}`,
		`{"kind":"race","prompt":"x","entrants":[` + strings.Repeat(one+",", 4) + one + `]}`,
		`{"kind":"race","prompt":"x","entrants":[` + one + `,1]}`,
		`{"kind":"race","prompt":"x","entrants":[` + one + `,{"player":"codex","title":"t"}]}`,
		`{"kind":"race","prompt":"x","entrants":[` + one + `,{"player":""}]}`,
		`{"kind":"race","prompt":"x","entrants":[` + one + `,{"player":"codex","model":" "}]}`,
		`{"kind":"race","prompt":"x","entrants":[` + one + `,{"player":"codex","model":"` + strings.Repeat("é", 129) + `"}]}`,
		`{"kind":"race","prompt":"x","entrants":[` + one + `,{"player":"codex","fallback":{}}]}`,
		`{"kind":"race","prompt":"x","entrants":[` + one + `,{"player":"codex","fallback":[` + one + `,` + one + `,` + one + `,` + one + `]}]}`,
		`{"kind":"race","prompt":"x","entrants":[` + one + `,{"player":"codex","fallback":[{"player":"claude","fallback":[]}]}]}`,
		`{"kind":"relay","prompt":"x"}`, `{"kind":"relay","prompt":"x","implementer":` + one + `}`,
		`{"kind":"relay","prompt":"x","implementer":` + one + `,"reviewer":` + one + `,"max_rounds":0}`,
		`{"kind":"relay","prompt":"x","implementer":` + one + `,"reviewer":` + one + `,"max_rounds":1.5}`,
		`{"kind":"relay","prompt":"x","implementer":` + one + `,"reviewer":` + one + `,"max_rounds":6}`,
		`{"kind":"relay","prompt":"x","implementer":` + one + `,"reviewer":` + one + `,"max_rounds":"3"}`,
	} {
		steps = append(steps, start("bad body "+body, bad, body))
	}

	approve := agentSpec("claude", "say VERDICT: APPROVE")
	return append(steps,
		// Relays.
		with(relay("relay", "  Write <a> greeting & \"more\" of it, for the whole wide world\nsecond line", 4,
			agentSpec("codex", "say One.;write greeting.txt v1;write new.txt n|write greeting.txt v2;say Two."),
			agentSpec("claude", "ask;say Please <fix>.~VERDICT: CHANGES|say Not yet, see:~```~VERDICT: APPROVE~```|say Fine & good.~**verdict: approve**")),
			verifyCommand("git status --short")),
		ended("relay ends", `"status":"done"`, `"verdict":"changes"`, `"verdict":"none"`, `"verdict":"approve"`, "denied",
			"Verification passed", "<review>", "asked for changes"),
		// After the end: a running relay's list depends on how far it got.
		get("run in the list", ok, "/api/projects/{pid}/runs"),
		keep("keep a relay", conflict, `{"session_id":"{m0}"}`),
		cancel("cancel an ended run", ok, "{run}"),
		with(relay("relay without approval", "x", 1, agentSpec("codex", "say nothing to do"), map[string]any{"player": "claude", "model": nil}),
			verifyCommand("exit 3")),
		ended("relay without approval ends", `"status":"done"`, "did not approve within 1 round(s)", "(no changes to tracked files)", `"ok":false`),
		with(relay("relay with fallbacks", "x", nil,
			agentSpec("codex", "write greeting.txt half;quota", agentSpec("claude", "quota"), agentSpec("antigravity", "write greeting.txt whole")),
			agentSpec("claude", "quota", agentSpec("codex", "say VERDICT: APPROVE"))),
			func(t *testing.T, s *reviewServer) { must(t, os.Remove(filepath.Join(project(s), "orchestra.json"))) }),
		ended("relay with fallbacks ends", `"status":"done"`, "codex hit a usage limit; continuing with claude in the same worktree.", `"active":false`),
		relay("relay out of fallbacks", "x", 2, agentSpec("codex", "quota", agentSpec("claude", "quota")), approve),
		ended("relay out of fallbacks ends", `"status":"failed"`, "The implementer stopped: scripted quota"),
		relay("relay with a bad reviewer", "x", 2, agentSpec("codex", "say ok"), agentSpec("claude", "error", agentSpec("codex", "say VERDICT: APPROVE"))),
		ended("relay with a bad reviewer ends", `"status":"failed"`, "The reviewer stopped: scripted error"),
		relay("relay with a failing agent", "x", 2, agentSpec("codex", "fail"), approve),
		ended("relay with a failing agent ends", `"status":"failed"`, "scripted failure"),
		relay("relay with leftovers", "x", 2, agentSpec("codex", "say ok"), agentSpec("claude", "stuck;say VERDICT: APPROVE")),
		ended("relay with leftovers ends", `"status":"failed"`, "could not confirm its cleanup"),
		relay("relay with agent settings", "x", 2,
			agentSpec("codex", "write .claude/settings.json {};write docs/Agents.md x;write greeting.txt y"), approve),
		ended("relay with agent settings ends", `"status":"failed"`, "agent configuration files (.claude/settings.json, docs/Agents.md), which the reviewer would"),
		relay("relay with hidden agent settings", "x", 2,
			agentSpec("codex", "write .gitignore build/;write build/notes/CLAUDE.md x;write tools/.codex x;write greeting.txt y"), approve),
		ended("relay with hidden agent settings ends", `"status":"failed"`, "agent configuration files (tools/.codex, build/notes/CLAUDE.md), which the reviewer would"),
		relay("fallback with agent settings", "x", 2, agentSpec("codex", "write .mcp.json {};quota", agentSpec("claude", "say no")), approve),
		ended("fallback with agent settings ends", `"status":"failed"`, "which the fallback agent (claude) would"),
		relay("relay with a lot of everything", strings.Repeat("é", 20000), 2, agentSpec("codex", "big 9000;files 205"),
			agentSpec("claude", "flood 300 é review text é, again and again é|say VERDICT: APPROVE")),
		ended("relay with a lot of everything ends", `"status":"done"`, "[task cut at 32 KB]", "[diff cut at 60 KB;", "[and 5 more]"),

		// Races.
		with(race("race", " Say <hi> to & everyone who is in this rather long sentence here, please\n!",
			agentSpec("codex", "ask;write greeting.txt first"), agentSpec("claude", "ask;write greeting.txt second"), agentSpec("antigravity", "ask;fail")),
			func(t *testing.T, s *reviewServer) {
				verifyCommand("git diff --shortstat")(t, s)
				runGit(t, project(s), "add", "orchestra.json")
				runGit(t, project(s), "commit", "-q", "-m", "config")
			}),
		// All entrants get to their question only if they work at the same time.
		runStep{name: "race entrants ask", waitFor: "waiting_permission"},
		start("second run", conflict, jsonText(map[string]any{"kind": "race", "prompt": "x", "entrants": two})),
		keep("keep while running", conflict, `{"session_id":"{m0}"}`),
		answer(2), answer(0), answer(1),
		ended("race ends", `"status":"done"`, "Entrant 3 (antigravity) stopped: ", "1 file changed"),
		keep("keep nothing", bad, `{"session_id":null}`),
		keep("keep a stranger", bad, `{"session_id":"stranger"}`),
		with(keep("keep into uncommitted changes", conflict, `{"session_id":"{m1}"}`), writeInProject("greeting.txt", "mine\n")),
		with(keep("keep", ok, `{"session_id":"{m1}"}`), inProject("checkout", "-q", "--", "greeting.txt")),
		keep("keep again", conflict, `{"session_id":"{m1}"}`),
		get("review of a lost entry", ok, "/api/sessions/{m0}/review"),
		race("race with a fallback", "x", agentSpec("codex", "quota", agentSpec("claude", "write a.txt a")), agentSpec("claude", "write b.txt b")),
		ended("race with a fallback ends", `"status":"done"`, "codex hit a usage limit"),
		keep("keep a replaced entry", bad, `{"session_id":"{m0}"}`),
		keep("keep the other entry", ok, `{"session_id":"{m1}"}`),
		race("race nobody finishes", "x", agentSpec("codex", "error"), agentSpec("claude", "quota")),
		ended("race nobody finishes ends", `"status":"failed"`, "no entrant finished its turn"),
		race("race to cancel", "x", agentSpec("codex", "write a.txt a;ask"), agentSpec("claude", "ask;wait")),
		runStep{name: "race to cancel asks", waitFor: "waiting_permission"},
		cancel("cancel", ok, "{run}"),
		ended("race to cancel ends", `"status":"cancelled"`, `"stop_reason": "cancelled"`),
		keep("keep a cancelled race", conflict, `{"session_id":"{m0}"}`),
		get("all runs", ok, "/api/projects/{pid}/runs"),
		// Stopping the server ends this one.
		race("race at shutdown", "x", agentSpec("codex", "ask"), agentSpec("claude", "ask")),
		runStep{name: "race at shutdown asks", waitFor: "waiting_permission"},
	)
}

func writeInProject(name, text string) func(*testing.T, *reviewServer) {
	return func(t *testing.T, s *reviewServer) {
		t.Helper()
		must(t, os.WriteFile(filepath.Join(project(s), name), []byte(text), 0o600))
	}
}

func TestAppRunsMatch(t *testing.T) {
	needGit(t)
	refTool, candTool := appTools(t)
	since := float64(time.Now().UnixNano()) / 1e9
	begin := func(tool string) *runServer {
		s := &runServer{reviewServer: startReview(t, tool, since)}
		plain := filepath.Join(t.TempDir(), "plain")
		must(t, os.Mkdir(plain, 0o700))
		ex := s.send(t, "POST", jsonBody("POST", "/api/projects", jsonText(map[string]any{"path": plain})))
		m := sessionIDPattern.FindStringSubmatch(ex.Body)
		if m == nil {
			t.Fatalf("%s: adding the plain folder answered %s %s", s.tool, ex.Status, ex.Body)
		}
		ex = s.send(t, "POST", jsonBody("POST", "/api/projects/"+m[1]+"/runs",
			`{"kind":"race","prompt":"x","entrants":[{"player":"codex"},{"player":"claude"}]}`))
		if ex.Status != "400 Bad Request" || ex.Body != `{"error":"Runs need a git project with at least one commit"}` {
			t.Errorf("%s: a run without git answered %s %s", s.tool, ex.Status, ex.Body)
		}
		return s
	}
	ref, cand := begin(refTool), begin(candTool)
	for _, st := range runSteps() {
		want, got := ref.step(t, st), cand.step(t, st)
		if diff := compareExchange(want, got); diff != "" {
			t.Errorf("%s: %s", st.name, diff)
			if os.Getenv(stopAtFirstEnv) == "1" {
				return
			}
		}
		if st.status != "" && want.Status != st.status {
			t.Errorf("%s: the reference answered %s, not %s: %s", st.name, want.Status, st.status, want.Body)
		}
		for _, part := range st.ended {
			if !strings.Contains(want.Body, part) {
				t.Errorf("%s: the reference has no %s:\n%.4000s", st.name, part, want.Body)
			}
		}
		if os.Getenv(showTextEnv) == "1" {
			t.Logf("%s: %s %s", st.name, want.Status, want.Body)
		}
	}
	left := func(s *runServer) string {
		s.stop(t)
		dir := project(s.reviewServer)
		bus, err := os.ReadFile(filepath.Join(dir, ".orchestra", "events.jsonl"))
		must(t, err)
		parts := []string{busEvent.ReplaceAllString(s.normalizeReview(t, appExchange{Body: string(bus)}).Body, "{evt}"),
			// Graph order: two merges in the same second have no fixed date order.
			runGit(t, dir, "log", "--topo-order", "--format=%B", "main"),
			runGit(t, dir, "ls-tree", "-r", "--name-only", "main"),
			runGit(t, dir, "for-each-ref", "--format=%(refname)"),
			runGit(t, dir, "status", "--porcelain")}
		parts = append(parts, storedRuns(t, s)...)
		return s.hideRun(t, strings.Join(parts, "\n---\n"))
	}
	want, got := left(ref), left(cand)
	if want != got {
		t.Errorf("what is left differs: %s", firstDifference(want, got))
	}
	for _, part := range []string{`"event_type": "REVIEW_VERDICT"`, "Race winner: Say <hi> to & everyone", "\nb.txt\n",
		"race kept", "race cancelled", "race failed", "relay done", `"max_rounds":4`} {
		if !strings.Contains(want, part) {
			t.Errorf("the reference left no %q:\n%.6000s", part, want)
		}
	}
	if strings.Contains(want, " running ") {
		t.Errorf("the reference left a run running")
	}
	if os.Getenv(showTextEnv) == "1" {
		t.Log(want)
	}
}

func (s *runServer) step(t *testing.T, st runStep) appExchange {
	t.Helper()
	if st.do != nil {
		st.do(t, s.reviewServer)
	}
	switch {
	case st.waitFor != "":
		s.waitRun(t, st.waitFor)
		return appExchange{}
	case st.ended != nil:
		s.waitRun(t, "")
		ex := s.request(t, "GET", req("GET", "/api/runs/{run}"))
		ex.Body += "\n" + s.journals(t)
		return ex
	}
	return s.request(t, st.method, st.raw)
}

// storedRuns is the runs table of a stopped server: what the other program would read
// from the same data folder.
func storedRuns(t *testing.T, s *runServer) []string {
	t.Helper()
	db, err := sql.Open("sqlite", "file:"+filepath.ToSlash(filepath.Join(s.data, "orchestra.db"))+"?mode=ro")
	must(t, err)
	defer db.Close()
	rows, err := db.Query("SELECT id, kind, status, state, typeof(created), updated>=created FROM runs ORDER BY rowid")
	must(t, err)
	defer rows.Close()
	var out []string
	for rows.Next() {
		var id, kind, status, state, created, ordered string
		must(t, rows.Scan(&id, &kind, &status, &state, &created, &ordered))
		row := s.normalizeReview(t, appExchange{Body: id + " " + state}).Body
		out = append(out, strings.Join([]string{kind, status, created, ordered, row}, " "))
	}
	must(t, rows.Err())
	return out
}

// brokenRunTools are mistakes a Rust port of the runs could make.
var brokenRunTools = []broken{
	{"a missing verdict approves", "internal/app/runs.go", `return verdict == "approve" || round >= max`, `return verdict != "changes" || round >= max`},
	{"a quoted verdict counts", "internal/app/runs.go", "fenced = !fenced\n", "fenced = false\n"},
	{"the reviewer's requests wait for the user", "internal/app/runs.go", "reviewPrompt(req.Prompt, round, d), true)", "reviewPrompt(req.Prompt, round, d), false)"},
	{"agent settings are only found at the top", "internal/app/runs.go", "hit := agentConfigNames[parts[len(parts)-1]]", "hit := len(parts) == 1 && agentConfigNames[parts[0]]"},
	{"agent settings in listed folders are missed", "internal/app/review.go", "return walkGuardFolders(t.cwd, paths, deleted)", "return paths, nil"},
	{"a file named like a settings folder passes", "internal/app/runs.go", "for _, part := range parts {", "for _, part := range parts[:len(parts)-1] {"},
	{"a fallback starts beside agent settings", "internal/app/runs.go",
		`c.guardFolder(member, "the fallback agent ("+fb.Player+")"); err != nil {`, `c.guardFolder(member, "the fallback agent ("+fb.Player+")"); err != nil && false {`},
	{"a failed cleanup counts as success", "internal/app/runs.go", "if t.cleanupErr != nil {", "if t.cleanupErr != nil && false {"},
	{"any error uses a fallback", "internal/app/runs.go", `if res.errKind != "quota" || len(next) == 0 {`, `if res.errKind == "" || len(next) == 0 {`},
	{"entrants run one after another", "internal/app/runs.go", "		}(i, spec)\n	}\n	wg.Wait()", "		}(i, spec)\n		wg.Wait()\n	}"},
	{"a second run may start", "internal/app/runs.go", `} else if active != "" {`, `} else if active == "x" {`},
	{"a replaced entry can be kept", "internal/app/runs.go", "SessionID == keep && run.State.Members[i].Active {", "SessionID == keep {"},
	{"a failed keep stays claimed", "internal/app/runs.go", "m.store.ClaimRun(id, runKeeping, runDone); rerr", "m.store.ClaimRun(id, runDone, runDone); rerr"},
	{"the losers stay", "internal/app/runs.go", "if mem.SessionID == keep || discarded", "if mem.SessionID != \"\" || discarded"},
	{"a cancelled run failed", "internal/app/runs.go", "	case ctx.Err() != nil:\n		c.status = runCancelled", "	case ctx.Err() != nil:\n		c.status = runFailed"},
	{"a long diff is sent whole", "internal/app/runs.go", "diff = cutHead(diff, reviewDiffBytes) +", "diff = diff +"},
	{"the review's start is stored", "internal/app/runs.go", "cutTail(rres.text, reviewStoreBytes)", "cutHead(rres.text, reviewStoreBytes)"},
}

// The runs test must notice a candidate tool with each of these mistakes (see
// TestTurnTestsCatchBrokenTools).
func TestRunTestsCatchBrokenTools(t *testing.T) {
	catchBrokenApps(t, "TestAppRunsMatch", "app_runs_test.go", brokenRunTools)
}
