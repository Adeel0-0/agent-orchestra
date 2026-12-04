package parity

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
	"testing"
	"time"
)

// Database tools open an Orchestra data folder with the real store code of one
// language (see dbtool/main.go for the commands). Set this to the full path of a
// candidate tool to compare it with the Go tool. Without it, the Go tool is compared
// with itself. The Go tool always makes the sample data and reads the result ("make"
// and "dump"), so the candidate only needs add-event, blocked, begin-cleanup, end-turn
// and hold.
const candidateDBEnv = "PARITY_CANDIDATE_DB"

const (
	// dbToolLimit is the longest one tool run may take.
	dbToolLimit = 60 * time.Second
	// exitOwned is the tool's exit code when another program holds the data folder.
	exitOwned = 3
)

func buildDBTool(out string, extra ...string) error {
	args := append([]string{"build", "-p", "2", "-o", out}, extra...)
	cmd := exec.Command("go", append(args, "./tests/parity/dbtool")...)
	cmd.Dir = filepath.Join("..", "..")
	if text, err := cmd.CombinedOutput(); err != nil {
		return fmt.Errorf("go build dbtool: %w\n%s", err, text)
	}
	return nil
}

// dbTools are the two tools one test compares.
type dbTools struct{ ref, cand string }

// toolsFor builds the Go tool into the test's own folder, which Go removes afterwards.
func toolsFor(t *testing.T) dbTools {
	t.Helper()
	ref := filepath.Join(t.TempDir(), exeName("dbtool"))
	if err := buildDBTool(ref); err != nil {
		t.Fatal(err)
	}
	cand := ref
	if path := os.Getenv(candidateDBEnv); path != "" {
		if !filepath.IsAbs(path) {
			t.Fatalf("%s must be a full path, got %q", candidateDBEnv, path)
		}
		cand = path
	}
	return dbTools{ref, cand}
}

type dbResult struct {
	exit           int
	stdout, stderr string
}

func runDB(t *testing.T, program string, args ...string) dbResult {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), dbToolLimit)
	defer cancel()
	cmd := exec.CommandContext(ctx, program, args...)
	var stdout, stderr strings.Builder
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	err := cmd.Run()
	var exit *exec.ExitError
	switch {
	case ctx.Err() != nil:
		t.Fatalf("%s %q did not finish within %s", filepath.Base(program), args, dbToolLimit)
	case errors.As(err, &exit):
	case err != nil:
		t.Fatalf("%s %q: %v", filepath.Base(program), args, err)
	}
	return dbResult{cmd.ProcessState.ExitCode(), strings.ReplaceAll(stdout.String(), "\r\n", "\n"), stderr.String()}
}

// dataFolder is one data folder made by the Go tool, with the ids of its sample data.
type dataFolder struct {
	dir string
	ids map[string]string // "{label}" -> id
}

func makeData(t *testing.T, tools dbTools) dataFolder {
	t.Helper()
	dir := filepath.Join(t.TempDir(), "data")
	r := runDB(t, tools.ref, "make", dir)
	if r.exit != 0 {
		t.Fatalf("make exited with %d: %s", r.exit, r.stderr)
	}
	ids := map[string]string{}
	for _, line := range strings.Split(strings.TrimSpace(r.stdout), "\n") {
		kind, rest, _ := strings.Cut(line, " ")
		i := strings.LastIndex(rest, " ")
		if (kind != "project" && kind != "session") || i < 0 {
			t.Fatalf("make printed %q", line)
		}
		ids["{"+rest[:i]+"}"] = rest[i+1:]
	}
	return dataFolder{dir, ids}
}

// fill replaces "{label}" with its id.
func (d dataFolder) fill(arg string) string {
	for label, id := range d.ids {
		arg = strings.ReplaceAll(arg, label, id)
	}
	return arg
}

// label replaces ids with "{label}" and sorts the lines, which the tool sorts by id.
func (d dataFolder) label(text string) string {
	for label, id := range d.ids {
		text = strings.ReplaceAll(text, id, label)
	}
	lines := strings.Split(strings.TrimRight(text, "\n"), "\n")
	sort.Strings(lines)
	return strings.Join(lines, "\n")
}

func (d dataFolder) dump(t *testing.T, tools dbTools) string {
	t.Helper()
	r := runDB(t, tools.ref, "dump", d.dir)
	if r.exit != 0 {
		t.Fatalf("dump exited with %d: %s", r.exit, r.stderr)
	}
	return r.stdout
}

// dbStep is one tool run in a flow. byCandidate picks the candidate tool for it in
// the candidate's flow; the reference flow always uses the Go tool.
type dbStep struct {
	byCandidate bool
	args        []string // after the command's <dir>; "{label}" is replaced by its id
}

func cand(args ...string) dbStep { return dbStep{true, args} }
func ref(args ...string) dbStep  { return dbStep{false, args} }

// flowResult is what one flow showed: each step's exit code and output (ids replaced
// by labels), then the Go dump of the folder.
type flowResult struct {
	steps []string
	dump  string
}

func runFlow(t *testing.T, tools dbTools, steps []dbStep, candidate bool) flowResult {
	t.Helper()
	data := makeData(t, tools)
	var out flowResult
	for _, s := range steps {
		program := tools.ref
		if candidate && s.byCandidate {
			program = tools.cand
		}
		args := []string{s.args[0], data.dir}
		for _, a := range s.args[1:] {
			args = append(args, data.fill(a))
		}
		r := runDB(t, program, args...)
		out.steps = append(out.steps, fmt.Sprintf("%v -> exit %d\n%s", s.args[:1], r.exit, data.label(r.stdout)))
	}
	out.dump = data.dump(t, tools)
	return out
}

// compareFlows runs the steps with the Go tool only, then with the candidate for the
// steps marked so, and requires the same results. It returns the Go flow.
func compareFlows(t *testing.T, tools dbTools, steps []dbStep) flowResult {
	t.Helper()
	want := runFlow(t, tools, steps, false)
	got := runFlow(t, tools, steps, true)
	for i := range want.steps {
		if got.steps[i] != want.steps[i] {
			t.Errorf("step %d %q:\ncandidate: %s\nGo:        %s", i+1, steps[i].args, got.steps[i], want.steps[i])
		}
	}
	if got.dump != want.dump {
		t.Errorf("the Go dump differs after the candidate's steps:\n%s", firstLineDifference(want.dump, got.dump))
	}
	return want
}

func firstLineDifference(want, got string) string {
	w, g := strings.Split(want, "\n"), strings.Split(got, "\n")
	for i := 0; i < len(w) || i < len(g); i++ {
		var a, b string
		if i < len(w) {
			a = w[i]
		}
		if i < len(g) {
			b = g[i]
		}
		if a != b {
			if os.Getenv(showTextEnv) != "1" {
				return fmt.Sprintf("first difference at line %d (set %s=1 to see the text)", i+1, showTextEnv)
			}
			return fmt.Sprintf("line %d\nGo:        %s\ncandidate: %s", i+1, a, b)
		}
	}
	return "(no line differs)"
}

// Each payload holds something a port could get wrong: non-ASCII text, escapes,
// JSON inside a string, nested values, and the event types that change a session.
var addedEvents = []dbStep{
	// First open after the crash: recovery must interrupt the running turn before
	// the new event is added, so the new event gets seq 3.
	cand("add-event", "{Running turn}", `{"type": "text.delta", "text": "Ünïcödé ✓ 中文 \"quoted\" \\ back\nslash 🎉 \u0001"}`),
	cand("add-event", "0123456789abcdef0123456789abcdef", `{"type": "notice"}`),
	cand("add-event", "{Fresh}", `["not", "an", "object"]`),
	cand("add-event", "{Fresh}", `{"type": "session.started", "backend_session_id": "backend-ü-2", "model": "m"}`),
	cand("add-event", "{Café ☕ plan}", `{"type": "tool.output", "id": "t9", "chunk": {"json": "{\"path\": \"C:\\\\tmp\\\\é\", \"ok\": true}", "list": [1, "two", null, false], "ключ": {"ü": []}}, "<html>": "a&b"}`),
	cand("add-event", "{Cancelled}", `{"type": "turn.completed", "stop_reason": "max_tokens"}`),
	cand("add-event", "{Router ✓}", `{"type": "turn.completed", "stop_reason": "cancelled", "extra": "naïve"}`),
	// Last, so no later open repairs its transcript mirror before Go reads the folder.
	cand("add-event", "{Merged with pending}", `{"type": "notice", "message": "Ünïcode after merge"}`),
}

// TestDatabaseParity holds the database comparisons in one test, so that its Go tool is
// built once and removed afterwards.
func TestDatabaseParity(t *testing.T) {
	tools := toolsFor(t)

	// Go makes a folder, the candidate adds events, Go reads everything.
	t.Run("candidate adds events Go reads", func(t *testing.T) {
		want := compareFlows(t, tools, addedEvents)
		// Make sure the comparison was not empty: the Go run must show the events.
		for _, text := range []string{"Ünïcödé ✓ 中文", `\"seq\": 3`, `"backend_session_id": "backend-ü-2"`, "ключ"} {
			if !strings.Contains(want.dump, text) {
				t.Errorf("the Go dump does not contain %q", text)
			}
		}
		if !strings.HasPrefix(want.steps[0], "[add-event] -> exit 0\nadded 3") ||
			!strings.HasPrefix(want.steps[1], "[add-event] -> exit 1") || !strings.HasPrefix(want.steps[2], "[add-event] -> exit 2") {
			t.Errorf("unexpected Go results: %q", want.steps)
		}
	})

	// The candidate must see the blocks Go saved, including a merged session whose only
	// block is its cleanup_pending record, and one Go adds later.
	t.Run("candidate sees Go blocks", func(t *testing.T) {
		want := compareFlows(t, tools, []dbStep{
			cand("blocked"),
			ref("add-event", "{Fresh}", `{"type": "message.user", "text": "héllo"}`),
			cand("blocked"),
		})
		for _, line := range []string{"blocked {Running turn} interrupted {alpha}", "blocked {Pending cleanup} cleanup_failed {alpha}",
			"blocked {Cleanup failed} cleanup_failed {alpha}", "blocked {Merged with pending} merged {alpha}"} {
			if !strings.Contains(want.steps[0], line) {
				t.Errorf("Go's first blocked list has no %q:\n%s", line, want.steps[0])
			}
		}
		if strings.Contains(want.steps[0], "{Fresh}") || !strings.Contains(want.steps[2], "blocked {Fresh} interrupted {beta}") {
			t.Errorf("Go's blocked lists did not follow the new turn:\n%s\n%s", want.steps[0], want.steps[2])
		}
	})

	// Blocks the candidate writes or removes must be what Go then sees.
	t.Run("candidate blocks Go", func(t *testing.T) {
		want := compareFlows(t, tools, []dbStep{
			cand("add-event", "{Fresh}", `{"type": "message.user", "text": "Grüße"}`),
			ref("blocked"),
			cand("begin-cleanup", "{Café ☕ plan}"),
			ref("blocked"),
			cand("end-turn", "{Cleanup failed}", "cancelled", "clean"),
			cand("end-turn", "{Café ☕ plan}", "idle", "unclean"),
			ref("blocked"),
			cand("end-turn", "{Café ☕ plan}", "idle", "clean"),
			ref("blocked"),
		})
		checks := []struct {
			step       int
			text       string
			wantInside bool
		}{
			{1, "blocked {Fresh} interrupted {beta}", true},
			{3, "{Café ☕ plan} cleanup_failed", true},
			{6, "{Cleanup failed}", false},
			{6, "{Café ☕ plan} cleanup_failed", true},
			{8, "{Café ☕ plan}", false},
			{8, "{Merged with pending} merged", true},
		}
		for _, c := range checks {
			if strings.Contains(want.steps[c.step], c.text) != c.wantInside {
				t.Errorf("step %d: contains %q should be %v:\n%s", c.step+1, c.text, c.wantInside, want.steps[c.step])
			}
		}
	})

	// Never both at once: while one tool holds the data folder, the other must refuse
	// every command and change nothing.
	for _, dir := range []struct{ name, holder, other string }{
		{"Go holds, candidate refuses", tools.ref, tools.cand},
		{"candidate holds, Go refuses", tools.cand, tools.ref},
	} {
		t.Run(dir.name, func(t *testing.T) {
			data := makeData(t, tools)
			// The first open after make repairs the transcripts of sessions without
			// events, so the folder is settled only after it.
			data.dump(t, tools)
			before := data.dump(t, tools)
			h := startDBHolder(t, dir.holder, data.dir)
			for _, args := range [][]string{
				{"add-event", data.dir, data.ids["{Fresh}"], `{"type": "message.user", "text": "x"}`},
				{"blocked", data.dir},
				{"begin-cleanup", data.dir, data.ids["{Fresh}"]},
				{"end-turn", data.dir, data.ids["{Cleanup failed}"], "idle", "clean"},
				{"hold", data.dir},
			} {
				if r := runDB(t, dir.other, args...); r.exit != exitOwned || r.stdout != "owned\n" {
					t.Errorf("%s while the folder is held: exit %d, output %q", args[0], r.exit, r.stdout)
				}
			}
			h.release(t)
			if after := data.dump(t, tools); after != before {
				t.Errorf("refused commands changed the folder:\n%s", firstLineDifference(before, after))
			}
		})
	}
}

type dbHolder struct {
	stdin io.WriteCloser
	cmd   *exec.Cmd
	done  chan error
}

// startDBHolder runs "hold" and waits until it prints "locked".
func startDBHolder(t *testing.T, program, dir string) *dbHolder {
	t.Helper()
	cmd := exec.Command(program, "hold", dir)
	stdin, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	cmd.Stderr = os.Stderr
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	h := &dbHolder{stdin, cmd, make(chan error, 1)}
	lines := make(chan string, 1)
	go func() {
		sc := bufio.NewScanner(stdout)
		if sc.Scan() {
			lines <- strings.TrimSpace(sc.Text())
		}
		close(lines)
		_, _ = io.Copy(io.Discard, stdout)
		h.done <- cmd.Wait()
	}()
	t.Cleanup(func() { _ = cmd.Process.Kill() })
	select {
	case line := <-lines:
		if line != "locked" {
			t.Fatalf("hold printed %q, want \"locked\"", line)
		}
	case <-time.After(dbToolLimit):
		t.Fatal("hold did not print \"locked\"")
	}
	return h
}

func (h *dbHolder) release(t *testing.T) {
	t.Helper()
	h.stdin.Close()
	select {
	case err := <-h.done:
		if err != nil {
			t.Fatalf("hold failed after release: %v", err)
		}
	case <-time.After(dbToolLimit):
		t.Fatal("hold did not exit after stdin closed")
	}
}

// brokenDBTools are mistakes a Rust store could make. Each changes the Go store code
// used by the candidate tool only; the reference tool stays unbroken.
var brokenDBTools = []broken{
	{"add-event drops non-ASCII text", "internal/app/jsonutil.go",
		"b.Write(k)\n\tb.WriteString(\": \")\n\tb.Write(v)",
		"b.Write(k)\n\tb.WriteString(\": \")\n\tb.Write(bytes.Map(func(r rune) rune { if r > 127 { return -1 }; return r }, v))"},
	{"cleanup_pending is ignored", "internal/app/store.go",
		"OR EXISTS(SELECT 1 FROM cleanup_pending WHERE session_id=sessions.id))`", "OR 0)`"},
	{"a new turn writes no cleanup_pending record", "internal/app/store.go",
		`if typ == "message.user" {`, `if typ == "message.user-" {`},
	{"opening skips recovery", "internal/app/store.go",
		"if err := s.recover(); err != nil {", "if err := error(nil); err != nil {"},
	{"the server lock is never taken", "internal/app/store.go",
		"if err := lockServerFile(f); err != nil {", "if err := error(nil); err != nil {"},
	{"the transcript mirror is not written", "internal/app/store.go",
		"if err := appendLine(s.TranscriptPath(sid), rec.Payload); err != nil {", "if err := error(nil); err != nil {"},
}

// The database tests must notice a candidate tool with each of these mistakes. They run
// in a separate `go test`, because a test cannot expect another test in its run to fail.
func TestDatabaseTestsCatchBrokenTools(t *testing.T) {
	skipWithoutOwnBuild(t)
	if os.Getenv(candidateDBEnv) != "" {
		t.Skip("broken database tools come from this checkout, so they are only compared with its own")
	}
	// Control run: with an unbroken tool the same command must pass, so a failure below
	// comes from the mistake and not from the setup.
	good := filepath.Join(t.TempDir(), exeName("good"))
	if err := buildDBTool(good); err != nil {
		t.Fatal(err)
	}
	if out, err := dbTestRun(good); err != nil {
		t.Fatalf("the database tests fail even with an unbroken tool: %v%s", err, out)
	}
	for _, b := range brokenDBTools {
		t.Run(b.name, func(t *testing.T) {
			bad := buildBrokenWith(t, b, buildDBTool)
			out, err := dbTestRun(bad)
			if err == nil {
				t.Fatalf("NOT CAUGHT: the database tests passed with this mistake\n%s", out)
			}
			// Only a failed check in db_test.go counts, not a failed build or setup.
			if !strings.Contains(string(out), "--- FAIL: Test") || !strings.Contains(firstFailure(string(out)), "db_test.go:") {
				t.Fatalf("the database tests did not run properly:\n%s", out)
			}
			t.Logf("caught: %s", firstFailure(string(out)))
		})
	}
}

func dbTestRun(candidate string) ([]byte, error) {
	cmd := exec.Command("go", "test", "-count=1", "-run", "^TestDatabaseParity$", ".")
	cmd.Env = append(os.Environ(), candidateDBEnv+"="+candidate)
	return cmd.CombinedOutput()
}
