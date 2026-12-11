package parity

import (
	"encoding/json"
	"fmt"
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

// The data endpoints (PR 3C-1): players, projects, sessions (created without a turn),
// search and attachments. Both tools serve a copy of the same data folder, made by the
// Go dbtool ("make"), with the same attachment files planted in it and the same file
// times. The project folders are shared: the copies' databases point at the seed's
// folders.
//
// Only two things are normalised, and only in these tests:
//   - ids the servers make: a 32-hex-digit id that isn't in the seed becomes {new-N},
//     numbered by first appearance in that server's answers (both get the same
//     requests in the same order);
//   - times the servers write: a "created", "updated" or "last_opened" value at or
//     after the moment the servers start becomes "{now}". Seeded times stay as they
//     are. When this changes a body, its Content-Length becomes {length}.

// attachmentTime is the file time both servers' attachments get.
var attachmentTime = time.Date(2026, 1, 2, 3, 4, 5, 0, time.UTC)

// seed is a dbtool data folder with its project and session ids.
type seed struct {
	dir      string
	projects map[string]string // name -> id
	sessions []string          // in the order dbtool made them; [0] is "Café ☕ plan" (alpha)
	known    map[string]bool
}

func makeSeed(t *testing.T) seed {
	t.Helper()
	tool := filepath.Join(t.TempDir(), exeName("dbtool"))
	if err := buildDBTool(tool); err != nil {
		t.Fatal(err)
	}
	s := seed{dir: filepath.Join(t.TempDir(), "seed"), projects: map[string]string{}, known: map[string]bool{}}
	out, err := exec.Command(tool, "make", s.dir).Output()
	if err != nil {
		t.Fatalf("dbtool make: %v", err)
	}
	for _, line := range strings.Split(strings.TrimSpace(string(out)), "\n") {
		fields := strings.Fields(line)
		if len(fields) < 3 {
			continue
		}
		id := fields[len(fields)-1]
		s.known[id] = true
		switch fields[0] {
		case "project":
			s.projects[fields[1]] = id
		case "session":
			s.sessions = append(s.sessions, id)
		}
	}
	if len(s.sessions) < 2 || s.projects["alpha"] == "" {
		t.Fatalf("dbtool make printed:\n%s", out)
	}
	// Attachments: two images of the first session, a folder named like one, and a
	// file outside the attachments folder.
	folder := filepath.Join(s.dir, "attachments", s.sessions[0])
	must(t, os.MkdirAll(filepath.Join(folder, "00000000000000bb.png"), 0o700))
	must(t, os.WriteFile(filepath.Join(folder, "0123456789abcdef.gif"), []byte("GIF89a<tiny & gif>"), 0o600))
	must(t, os.WriteFile(filepath.Join(folder, "00000000000000aa.png"), []byte("\x89PNG\r\n\x1a\nnot really"), 0o600))
	must(t, os.WriteFile(filepath.Join(s.dir, "secret.gif"), []byte("GIF89a secret"), 0o600))
	// A file the project paths can't name as a folder.
	must(t, os.WriteFile(filepath.Join(s.dir, "folders", "file.txt"), []byte("x"), 0o600))
	return s
}

func must(t *testing.T, err error) {
	t.Helper()
	if err != nil {
		t.Fatal(err)
	}
}

// gitProject makes a git repository with one commit under the seed's folders. Without
// git the calling (sub)test is skipped, or fails when CI is set. The test's git
// ignores the user's and the system's settings.
func gitProject(t *testing.T, s seed) string {
	t.Helper()
	if _, err := exec.LookPath("git"); err != nil {
		if os.Getenv("CI") != "" {
			t.Fatal("git is not on PATH")
		}
		t.Skip("git is not on PATH")
	}
	config := filepath.Join(t.TempDir(), "gitconfig")
	must(t, os.WriteFile(config, nil, 0o600))
	dir := filepath.Join(s.dir, "folders", "repo")
	must(t, os.MkdirAll(dir, 0o700))
	for _, args := range [][]string{{"init", "-q"}, {"-c", "user.name=t", "-c", "user.email=t@example.invalid",
		"-c", "commit.gpgsign=false", "commit", "-q", "--allow-empty", "-m", "first"}} {
		cmd := exec.Command("git", append([]string{"-C", dir}, args...)...)
		cmd.Env = append(os.Environ(), "GIT_CONFIG_GLOBAL="+config, "GIT_CONFIG_NOSYSTEM=1")
		if out, err := cmd.CombinedOutput(); err != nil {
			t.Fatalf("git %v: %v\n%s", args, err, out)
		}
	}
	return dir
}

// dataServers starts both tools on copies of the seed, with the attachment times set
// and, on Windows, a junction planted where an attachment name is looked up.
func dataServers(t *testing.T, s seed) (ref, cand *appServer) {
	t.Helper()
	refTool, candTool := appTools(t)
	start := func(tool string) *appServer {
		data := filepath.Join(t.TempDir(), "data")
		copyTree(t, s.dir, data)
		folder := filepath.Join(data, "attachments", s.sessions[0])
		for _, name := range []string{"0123456789abcdef.gif", "00000000000000aa.png"} {
			must(t, os.Chtimes(filepath.Join(folder, name), attachmentTime, attachmentTime))
		}
		if runtime.GOOS == "windows" {
			link := filepath.Join(folder, "00000000000000cc.gif")
			if out, err := exec.Command("cmd", "/d", "/c", "mklink", "/J", link, data).CombinedOutput(); err != nil {
				t.Fatalf("mklink /J: %v\n%s", err, out)
			}
		}
		return startAppIn(t, tool, data, "api")
	}
	return start(refTool), start(candTool)
}

var (
	idPattern = regexp.MustCompile(`[0-9a-f]{32,}`)
	// objectPattern finds the innermost JSON objects: the projects and sessions the
	// data routes answer with are flat.
	objectPattern = regexp.MustCompile(`\{[^{}]*\}`)
	objectID      = regexp.MustCompile(`"id":"([0-9a-f]{32})"`)
	timePattern   = regexp.MustCompile(`"(created|updated|last_opened)":(-?[0-9][0-9.eE+-]*)`)
)

// dataNormalizer replaces one server's new ids and times (see the top of this file).
type dataNormalizer struct {
	known map[string]bool
	ids   map[string]string
	since float64
}

// apply normalises one answer. A time becomes {now} only if it lies between the
// test's start and a minute from now. "created" is normalised only in an object whose
// id the seed didn't make. In a seeded object, "updated" can still be new: opening the
// data folder marks the seed's running turn interrupted and its unconfirmed cleanup
// failed, each at its own moment ("Running turn" and "Pending cleanup"); and
// "last_opened" changes when a seeded project is added again. Every seeded time the
// servers didn't write is older than the test's start, so it stays exact. Before
// Content-Length is hidden, it must be the raw body's length.
func (n *dataNormalizer) apply(t *testing.T, ex appExchange) appExchange {
	t.Helper()
	now := float64(time.Now().Add(time.Minute).UnixNano()) / 1e9
	body := objectPattern.ReplaceAllStringFunc(ex.Body, func(obj string) string {
		id := objectID.FindStringSubmatch(obj)
		seeded := id != nil && n.known[id[1]]
		return timePattern.ReplaceAllStringFunc(obj, func(m string) string {
			parts := timePattern.FindStringSubmatch(m)
			if seeded && parts[1] == "created" {
				return m
			}
			if v, err := strconv.ParseFloat(parts[2], 64); err == nil && v >= n.since && v <= now {
				return `"` + parts[1] + `":"{now}"`
			}
			return m
		})
	})
	body = idPattern.ReplaceAllStringFunc(body, func(id string) string {
		if len(id) != 32 || n.known[id] {
			return id
		}
		if _, ok := n.ids[id]; !ok {
			n.ids[id] = fmt.Sprintf("{new-%d}", len(n.ids)+1)
		}
		return n.ids[id]
	})
	if body != ex.Body {
		for i, h := range ex.Headers {
			if length, ok := strings.CutPrefix(h, "Content-Length: "); ok {
				if length != strconv.Itoa(len(ex.Body)) {
					t.Errorf("Content-Length %s, but the body has %d bytes", length, len(ex.Body))
				}
				ex.Headers[i] = "Content-Length: {length}"
			}
		}
		ex.Body = body
	}
	return ex
}

func jsonText(v any) string {
	b, err := json.Marshal(v)
	if err != nil {
		panic(err)
	}
	return string(b)
}

// dataCases are the requests, in order: later ones see what earlier POSTs made.
func dataCases(s seed) []appCase {
	alpha, beta := s.projects["alpha"], s.projects["beta"]
	alphaPath := filepath.Join(s.dir, "folders", "alpha")
	sid, other := s.sessions[0], s.sessions[1]
	sessions := "/api/projects/" + alpha + "/sessions"
	search := "/api/projects/" + alpha + "/search?q="
	path := func(p any) string { return jsonText(map[string]any{"path": p}) }
	cases := []appCase{
		c("players", "GET", req("GET", "/api/players")),
		c("players HEAD", "HEAD", req("HEAD", "/api/players")),
		c("projects", "GET", req("GET", "/api/projects")),
		c("project again", "POST", jsonBody("POST", "/api/projects", path(alphaPath))),
		c("project with separator", "POST", jsonBody("POST", "/api/projects", path(alphaPath+string(filepath.Separator)))),
		c("project missing", "POST", jsonBody("POST", "/api/projects", path(filepath.Join(s.dir, "nowhere")))),
		c("project file", "POST", jsonBody("POST", "/api/projects", path(filepath.Join(s.dir, "folders", "file.txt")))),
		c("project empty path", "POST", jsonBody("POST", "/api/projects", path(""))),
		c("project space path", "POST", jsonBody("POST", "/api/projects", path("  "))),
		c("project null path", "POST", jsonBody("POST", "/api/projects", path(nil))),
		c("project number path", "POST", jsonBody("POST", "/api/projects", path(5))),
		c("project NUL path", "POST", jsonBody("POST", "/api/projects", path(alphaPath+"\x00"))),
		c("project no path", "POST", jsonBody("POST", "/api/projects", `{}`)),
		c("project extra field", "POST", jsonBody("POST", "/api/projects", `{"path":"x","extra":1}`)),
		c("project bad JSON", "POST", jsonBody("POST", "/api/projects", `{"path":`)),
		c("project list body", "POST", jsonBody("POST", "/api/projects", `[1]`)),
		c("project text body", "POST", reqBody("POST", "/api/projects", path(alphaPath), "Content-Type: text/plain")),
		c("projects after", "GET", req("GET", "/api/projects")),
		c("sessions alpha", "GET", req("GET", sessions)),
		c("sessions beta", "GET", req("GET", "/api/projects/"+beta+"/sessions")),
		c("sessions missing", "GET", req("GET", "/api/projects/missing/sessions")),
		c("sessions bad UTF-8", "GET", req("GET", "/api/projects/%FF/sessions")),
		c("session defaults", "POST", jsonBody("POST", sessions, `{}`)),
		c("session values", "POST", jsonBody("POST", sessions,
			`{"player":"codex","model":" m ","permission":"read-only","title":"<b>T</b> & co","isolated":false}`)),
		c("session null title", "POST", jsonBody("POST", sessions, `{"title":null,"model":null}`)),
		c("session openrouter", "POST", jsonBody("POST", sessions, `{"player":"openrouter","model":"vendor/x"}`)),
	}
	for _, e := range []struct{ name, body string }{
		{"unknown player", `{"player":"nobody"}`},
		{"null player", `{"player":null}`},
		{"number player", `{"player":1}`},
		{"unknown permission", `{"permission":"root"}`},
		{"empty model", `{"model":""}`},
		{"space model", `{"model":"   "}`},
		{"number model", `{"model":5}`},
		{"long model", jsonText(map[string]any{"model": strings.Repeat("m", 257)})},
		{"longest model", jsonText(map[string]any{"model": strings.Repeat("é", 256)})},
		{"openrouter without model", `{"player":"openrouter"}`},
		{"empty title", `{"title":""}`},
		{"space title", `{"title":"  "}`},
		{"long title", jsonText(map[string]any{"title": strings.Repeat("t", 201)})},
		{"number title", `{"title":7}`},
		{"isolated text", `{"isolated":"yes"}`},
		{"isolated null", `{"isolated":null}`},
		{"isolated without git", `{"isolated":true}`},
		{"extra field", `{"other":1}`},
		{"bad JSON", `{`},
	} {
		cases = append(cases, c("session "+e.name, "POST", jsonBody("POST", sessions, e.body)))
	}
	cases = append(cases,
		c("session missing project", "POST", jsonBody("POST", "/api/projects/missing/sessions", `{}`)),
		c("session bad UTF-8 project", "POST", jsonBody("POST", "/api/projects/%FF/sessions", `{}`)),
		c("sessions alpha after", "GET", req("GET", sessions)),
		// Longer than Go's 2048-byte buffer: no Content-Length.
		c("sessions alpha after HEAD", "HEAD", req("HEAD", sessions)),
		c("sessions alpha after HTTP/1.0", "GET",
			"GET "+sessions+" HTTP/1.0\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\n\r\n"),
	)
	for _, q := range []string{"PLAN", "caf%C3%A9", "GR%C3%9C%C3%9FE", "backslash", "plan+backslash", "build",
		"read_file", "secret-ish", "%20%20ru%20", "x", "", "%20x%20", "%FF%FE", strings.Repeat("a", 201),
		strings.Repeat("%C3%A9", 100), "%ZZ&q=lint", "zzz-nothing", "%E2%80%AEplan"} {
		cases = append(cases, c("search "+q, "GET", req("GET", search+q)))
	}
	cases = append(cases,
		c("search no q", "GET", req("GET", "/api/projects/"+alpha+"/search")),
		c("search other project", "GET", req("GET", "/api/projects/"+beta+"/search?q=plan")),
		c("search missing project", "GET", req("GET", "/api/projects/missing/search?q=plan")),
		c("search missing project bad q", "GET", req("GET", "/api/projects/missing/search?q=x")),
		c("search bad UTF-8 project", "GET", req("GET", "/api/projects/%FF/search?q=plan")),
	)
	att := "/api/sessions/" + sid + "/attachments/"
	gif := att + "0123456789abcdef.gif"
	date, before, after := "Fri, 02 Jan 2026 03:04:05 GMT", "Fri, 02 Jan 2026 03:04:04 GMT", "Fri, 02 Jan 2026 03:04:06 GMT"
	cases = append(cases,
		c("attachment gif", "GET", req("GET", gif)),
		c("attachment png", "GET", req("GET", att+"00000000000000aa.png")),
		c("attachment HEAD", "HEAD", req("HEAD", gif)),
		c("attachment range", "GET", req("GET", gif, "Range: bytes=0-5")),
		c("attachment bad range", "GET", req("GET", gif, "Range: bytes=99-")),
		c("attachment modified since same", "GET", req("GET", gif, "If-Modified-Since: "+date)),
		c("attachment modified since before", "GET", req("GET", gif, "If-Modified-Since: "+before)),
		c("attachment modified since RFC850", "GET", req("GET", gif, "If-Modified-Since: Friday, 02-Jan-26 03:04:05 GMT")),
		c("attachment modified since ANSIC", "GET", req("GET", gif, "If-Modified-Since: Fri Jan  2 03:04:06 2026")),
		c("attachment modified since junk", "GET", req("GET", gif, "If-Modified-Since: yesterday")),
		c("attachment unmodified since before", "GET", req("GET", gif, "If-Unmodified-Since: "+before)),
		c("attachment unmodified since after", "GET", req("GET", gif, "If-Unmodified-Since: "+after)),
		c("attachment if-range date", "GET", req("GET", gif, "Range: bytes=0-2", "If-Range: "+date)),
		c("attachment if-range old", "GET", req("GET", gif, "Range: bytes=0-2", "If-Range: "+before)),
		c("attachment if-range tag", "GET", req("GET", gif, "Range: bytes=0-2", `If-Range: "x"`)),
		c("attachment if-none-match", "GET", req("GET", gif, "If-None-Match: *")),
		c("attachment if-match", "GET", req("GET", gif, `If-Match: "x"`)),
		c("attachment POST", "POST", req("POST", gif)),
		c("attachment other session", "GET", req("GET", "/api/sessions/"+other+"/attachments/0123456789abcdef.gif")),
		c("attachment missing session", "GET", req("GET", "/api/sessions/missing/attachments/0123456789abcdef.gif")),
		c("attachment bad UTF-8 session", "GET", req("GET", "/api/sessions/%FF/attachments/0123456789abcdef.gif")),
		c("attachment folder", "GET", req("GET", att+"00000000000000bb.png")),
		c("attachment junction", "GET", req("GET", att+"00000000000000cc.gif")),
		c("attachment missing file", "GET", req("GET", att+"00000000000000dd.gif")),
	)
	for _, name := range []string{"..%2Fsecret.gif", "..%5C..%5C..%5Csecret.gif", "../../../secret.gif",
		"%2E%2E%5Csecret.gif", "C:%5Csecret.gif", "C:secret.gif", "%5C%5Cserver%5Cshare%5Ca.gif", "%2Fsecret.gif",
		"..", "0123456789abcdef.gif%00", "0123456789abcdef.gif%00.png", "0123456789ABCDEF.gif",
		"0123456789abcdef.exe", "0123456789abcdef.gif:stream", "0123456789abcdef.gif%20", "x.gif"} {
		cases = append(cases, c("attachment name "+name, "GET", req("GET", att+name)))
	}
	return cases
}

func TestAppDataMatches(t *testing.T) {
	s := makeSeed(t)
	since := float64(time.Now().UnixNano()) / 1e9
	ref, cand := dataServers(t, s)
	refNorm := &dataNormalizer{known: s.known, ids: map[string]string{}, since: since}
	candNorm := &dataNormalizer{known: s.known, ids: map[string]string{}, since: since}
	// A few answers the reference must give, so the cases test what they say.
	sanity := map[string]string{
		"players":                        "200 OK",
		"project again":                  "201 Created",
		"session defaults":               "201 Created",
		"session unknown player":         "400 Bad Request",
		"search PLAN":                    "200 OK",
		"search x":                       "400 Bad Request",
		"attachment gif":                 "200 OK",
		"attachment modified since same": "304 Not Modified",
		"attachment range":               "206 Partial Content",
		"attachment folder":              "404 Not Found",
		"attachment junction":            "404 Not Found",
		"attachment other session":       "404 Not Found",
	}
	for _, tc := range dataCases(s) {
		want := refNorm.apply(t, ref.send(t, tc.method, tc.raw))
		got := candNorm.apply(t, cand.send(t, tc.method, tc.raw))
		if diff := compareExchange(want, got); diff != "" {
			t.Errorf("%s: %s", tc.name, diff)
		}
		if status, ok := sanity[tc.name]; ok && want.Status != status {
			t.Errorf("%s: the reference answered %s, not %s: %s", tc.name, want.Status, status, want.Body)
		}
	}
	t.Run("git project", func(t *testing.T) {
		gitCases(t, s, ref, cand, refNorm, candNorm)
	})
}

// gitCases adds a git project on each tool: its new id differs per server, so each
// server is asked about its own. A session there starts from the repository's HEAD
// (base_commit).
func gitCases(t *testing.T, s seed, ref, cand *appServer, refNorm, candNorm *dataNormalizer) {
	repo := gitProject(t, s)
	add := jsonBody("POST", "/api/projects", jsonText(map[string]any{"path": repo}))
	ids := map[*appServer]string{}
	for _, srv := range []*appServer{ref, cand} {
		var p struct{ ID string }
		ex := srv.send(t, "POST", add)
		if err := json.Unmarshal([]byte(ex.Body), &p); err != nil || p.ID == "" {
			t.Fatalf("%s: git project: %s %s", srv.tool, ex.Status, ex.Body)
		}
		ids[srv] = p.ID
	}
	for _, step := range []struct{ name, method, path, body string }{
		{"git session", "POST", "/sessions", `{"title":"on HEAD"}`},
		{"git sessions", "GET", "/sessions", ""},
		{"git search", "GET", "/search?q=HEAD", ""},
	} {
		raw := func(srv *appServer) string {
			target := "/api/projects/" + ids[srv] + step.path
			if step.body == "" {
				return req(step.method, target)
			}
			return jsonBody(step.method, target, step.body)
		}
		want := refNorm.apply(t, ref.send(t, step.method, raw(ref)))
		got := candNorm.apply(t, cand.send(t, step.method, raw(cand)))
		if diff := compareExchange(want, got); diff != "" {
			t.Errorf("%s: %s", step.name, diff)
		}
		if step.name == "git session" && !strings.Contains(want.Body, `"base_commit":"`) {
			t.Errorf("git session has no base commit: %s", want.Body)
		}
	}
	isolatedCases(t, ref, cand, refNorm, candNorm, ids)
}

// worktreeID is the random folder name of an isolated session's worktree.
var worktreeID = regexp.MustCompile(`(worktrees(?:/|\\\\)\{new-[0-9]+\}(?:/|\\\\))[0-9a-f]{8}"`)

// isolatedCases makes an isolated session on each tool and compares its answer and its
// diff: fresh, after the same change in each worktree, and after its .git link was
// changed. Each worktree is under its own server's data folder, which the answers
// name as {data}.
func isolatedCases(t *testing.T, ref, cand *appServer, refNorm, candNorm *dataNormalizer, ids map[*appServer]string) {
	norm := func(srv *appServer, n *dataNormalizer, ex appExchange) appExchange {
		quoted := jsonText(srv.data)
		ex = n.apply(t, ex)
		ex.Body = strings.ReplaceAll(ex.Body, quoted[1:len(quoted)-1], "{data}")
		ex.Body = worktreeID.ReplaceAllString(ex.Body, `${1}{id}"`)
		return ex
	}
	type made struct{ ID, Worktree string }
	sessions := map[*appServer]made{}
	var answers [2]appExchange
	for i, srv := range []*appServer{ref, cand} {
		n := map[int]*dataNormalizer{0: refNorm, 1: candNorm}[i]
		ex := srv.send(t, "POST", jsonBody("POST", "/api/projects/"+ids[srv]+"/sessions", `{"isolated":true}`))
		var m made
		if err := json.Unmarshal([]byte(ex.Body), &m); err != nil || m.Worktree == "" {
			t.Fatalf("%s: isolated session: %s %s", srv.tool, ex.Status, ex.Body)
		}
		sessions[srv] = m
		answers[i] = norm(srv, n, ex)
	}
	if diff := compareExchange(answers[0], answers[1]); diff != "" {
		t.Errorf("isolated session: %s", diff)
	}
	if !strings.Contains(answers[0].Body, `"worktree":"{data}`) {
		t.Errorf("isolated session not under the data folder: %s", answers[0].Body)
	}
	steps := []struct {
		name   string
		change func(worktree string)
	}{
		{"isolated diff", func(string) {}},
		{"isolated diff after a change", func(wt string) {
			must(t, os.WriteFile(filepath.Join(wt, "made.txt"), []byte("new\n"), 0o600))
			must(t, os.WriteFile(filepath.Join(wt, ".gitattributes"), []byte("*.txt text\n"), 0o600))
			cmd := exec.Command("git", "-C", wt, "add", ".gitattributes")
			if out, err := cmd.CombinedOutput(); err != nil {
				t.Fatalf("git add: %v\n%s", err, out)
			}
		}},
		{"isolated diff with a changed .git link", func(wt string) {
			link := filepath.Join(wt, ".git")
			os.Remove(link) // Git for Windows marks it hidden
			must(t, os.WriteFile(link, []byte("gitdir: elsewhere\n"), 0o600))
		}},
	}
	for _, step := range steps {
		for i, srv := range []*appServer{ref, cand} {
			n := map[int]*dataNormalizer{0: refNorm, 1: candNorm}[i]
			step.change(sessions[srv].Worktree)
			answers[i] = norm(srv, n, srv.send(t, "GET", req("GET", "/api/sessions/"+sessions[srv].ID+"/diff")))
		}
		if diff := compareExchange(answers[0], answers[1]); diff != "" {
			t.Errorf("%s: %s", step.name, diff)
		}
	}
	if !strings.HasPrefix(answers[0].Status, "409 ") {
		t.Errorf("a changed .git link was not refused: %s %s", answers[0].Status, answers[0].Body)
	}
}
