package parity

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"sort"
	"strings"
	"sync"
	"testing"
	"time"
)

// Tools tools run the file and shell tools that API models use, with the real code
// of one language (see tooltool/main.go and crates/orchestra/examples/tool_tool.rs).
// Set these to the full paths of two tools to compare them. Without them, the Go
// tool is compared with itself. The shell scenarios always use the Go tool as the
// helper program that commands run.
const (
	referenceToolsEnv = "PARITY_REFERENCE_TOOLS"
	candidateToolsEnv = "PARITY_CANDIDATE_TOOLS"
)

// toolsLimit is the longest one tool run may take.
const toolsLimit = 120 * time.Second

var toolToolOnce struct {
	sync.Once
	dir, path string
	err       error
}

func buildToolTool(out string, extra ...string) error {
	args := append([]string{"build", "-p", "2", "-o", out}, extra...)
	cmd := exec.Command("go", append(args, "./tests/parity/tooltool")...)
	cmd.Dir = filepath.Join("..", "..")
	if text, err := cmd.CombinedOutput(); err != nil {
		return fmt.Errorf("go build tooltool: %w\n%s", err, text)
	}
	return nil
}

// goToolTool is this checkout's Go tool, built once.
func goToolTool(t *testing.T) string {
	t.Helper()
	toolToolOnce.Do(func() {
		toolToolOnce.dir, toolToolOnce.err = os.MkdirTemp("", "parity-tooltool")
		if toolToolOnce.err != nil {
			return
		}
		toolToolOnce.path = filepath.Join(toolToolOnce.dir, exeName("tooltool"))
		toolToolOnce.err = buildToolTool(toolToolOnce.path)
	})
	if toolToolOnce.err != nil {
		t.Fatal(toolToolOnce.err)
	}
	return toolToolOnce.path
}

func toolTool(t *testing.T, env string) string {
	t.Helper()
	if path := os.Getenv(env); path != "" {
		if !filepath.IsAbs(path) {
			t.Fatalf("%s must be a full path, got %q", env, path)
		}
		return path
	}
	return goToolTool(t)
}

// runToolTool feeds calls (one JSON object each) to one tool and returns its output
// lines with base written as "<base>".
func runToolTool(t *testing.T, program, base string, env []string, calls []string, args ...string) []string {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), toolsLimit)
	defer cancel()
	cmd := exec.CommandContext(ctx, program, args...)
	cmd.Dir = base
	cmd.Env = env
	cmd.Stdin = strings.NewReader(strings.Join(calls, "\n") + "\n")
	var stderr strings.Builder
	cmd.Stderr = &stderr
	out, err := cmd.Output()
	if err != nil {
		t.Fatalf("%s %q: %v\nstdout: %s\nstderr: %s", filepath.Base(program), args, err, out, stderr.String())
	}
	text := strings.ReplaceAll(string(out), "\r\n", "\n")
	for _, b := range basePaths(base) {
		quoted, _ := json.Marshal(b)
		text = strings.ReplaceAll(text, string(quoted[1:len(quoted)-1]), "<base>")
	}
	lines := strings.Split(strings.TrimRight(text, "\n"), "\n")
	if len(lines) != len(calls) {
		t.Fatalf("%s: %d answers for %d calls:\n%s\nstderr: %s", filepath.Base(program), len(lines), len(calls), text, stderr.String())
	}
	return lines
}

// basePaths are the spellings of base a tool may print, longest first.
func basePaths(base string) []string {
	paths := []string{base}
	if real, err := filepath.EvalSymlinks(base); err == nil && real != base {
		paths = append(paths, real)
	}
	sort.Slice(paths, func(i, j int) bool { return len(paths[i]) > len(paths[j]) })
	return paths
}

// jsonInner is s as a JSON string without the quotes, for building calls.
func jsonInner(s string) string {
	b, _ := json.Marshal(s)
	return string(b[1 : len(b)-1])
}

// makeToolsWorkspace fills base with the project ("root") and a folder outside it.
func makeToolsWorkspace(t *testing.T, base string) {
	t.Helper()
	root := filepath.Join(base, "root")
	files := map[string]string{
		"root/a.txt": "a\nb\n", "root/crlf.txt": "x\r\ny\r\n", "root/uni.txt": "café ✓\u2028next\n",
		"root/sub/b.py": "print('b')\nsecret = 1\n", "root/sub/deep/c.py": "c\n",
		"root/.git/config": "original", "root/.orchestra/state.json": "{}",
		"root/node_modules/x.py": "secret\n", "root/bin": "a\x00b", "root/latin1": "caf\xe9",
		"root/big": strings.Repeat("x", 20000), "root/[ab].txt": "brackets\n",
		"root/many.txt": strings.Repeat("line\n", 250), "outside/secret.txt": "secret\n",
	}
	for rel, text := range files {
		writeFile(t, filepath.Join(base, filepath.FromSlash(rel)), text, 0o644)
	}
	if err := os.Link(filepath.Join(root, ".git", "config"), filepath.Join(root, "hard.txt")); err != nil {
		t.Fatal(err)
	}
	outside := filepath.Join(base, "outside")
	if runtime.GOOS == "windows" {
		for link, target := range map[string]string{
			"junc": outside, "inj": filepath.Join(root, "sub"), "dang": filepath.Join(outside, "missing"),
			"gitj": filepath.Join(root, ".git"),
		} {
			out, err := exec.Command("cmd.exe", "/c", "mklink", "/J", filepath.Join(root, link), target).CombinedOutput()
			if err != nil {
				t.Fatalf("mklink /J: %v %s", err, out)
			}
		}
		return
	}
	for link, target := range map[string]string{
		"junc": outside, "inj": filepath.Join(root, "sub"), "dang": filepath.Join(outside, "missing.txt"),
		"gitj": filepath.Join(root, ".git"), "alias.txt": filepath.Join(root, "a.txt"),
	} {
		if err := os.Symlink(target, filepath.Join(root, link)); err != nil {
			t.Fatal(err)
		}
	}
}

// snapshotTree lists everything below dir without following links: each entry's
// relative path, kind and (for files) contents.
func snapshotTree(t *testing.T, dir string) []string {
	t.Helper()
	var out []string
	err := filepath.WalkDir(dir, func(p string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		rel, _ := filepath.Rel(dir, p)
		rel = filepath.ToSlash(rel)
		switch {
		case d.IsDir():
			out = append(out, rel+"/")
		case d.Type().IsRegular():
			data, err := os.ReadFile(p)
			if err != nil {
				return err
			}
			out = append(out, fmt.Sprintf("%s = %q", rel, data))
		default:
			out = append(out, rel+" (link)")
		}
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
	return out
}

// fileCalls are the file tool calls; "<outside>" becomes the outside folder.
func fileCalls(outside string) []string {
	calls := []string{
		`{"tool":"read_file","args":{"path":"a.txt"}}`,
		`{"tool":"read_file","args":{}}`,
		`{"tool":"read_file","args":{"path":"crlf.txt","offset":1}}`,
		`{"tool":"read_file","args":{"path":"uni.txt","limit":1}}`,
		`{"tool":"read_file","args":{"path":"many.txt"}}`,
		`{"tool":"read_file","args":{"path":"many.txt","offset":240,"limit":5}}`,
		`{"tool":"read_file","args":{"path":"many.txt","offset":999}}`,
		`{"tool":"read_file","args":{"path":"many.txt","offset":-1}}`,
		`{"tool":"read_file","args":{"path":"many.txt","limit":2001}}`,
		`{"tool":"read_file","args":{"path":"many.txt","limit":2.0}}`,
		`{"tool":"read_file","args":{"path":"many.txt","offset":1e1}}`,
		`{"tool":"read_file","args":{"path":"many.txt","offset":"1"}}`,
		`{"tool":"read_file","args":{"path":"many.txt","offset":99999999999999999999}}`,
		`{"tool":"read_file","args":{"path":"big"}}`,
		`{"tool":"read_file","args":{"path":"bin"}}`,
		`{"tool":"read_file","args":{"path":"latin1"}}`,
		`{"tool":"read_file","args":{"path":"missing"}}`,
		`{"tool":"read_file","args":{"path":"sub"}}`,
		`{"tool":"read_file","args":{"path":4}}`,
		`{"tool":"read_file","args":{"path":null}}`,
		`{"tool":"read_file","args":{"path":""}}`,
		`{"tool":"read_file","args":{"path":"a\u0000b"}}`,
		`{"tool":"read_file","args":{"path":".git/config"}}`,
		`{"tool":"read_file","args":{"path":"hard.txt"}}`,
		`{"tool":"list_dir","args":{}}`,
		`{"tool":"list_dir","args":{"path":"sub"}}`,
		`{"tool":"list_dir","args":{"path":"a.txt"}}`,
		`{"tool":"list_dir","args":{"path":"missing"}}`,
		`{"tool":"glob","args":{"pattern":"*.txt"}}`,
		`{"tool":"glob","args":{"pattern":"**/*.py"}}`,
		`{"tool":"glob","args":{"pattern":"**"}}`,
		`{"tool":"glob","args":{"pattern":"sub/*"}}`,
		`{"tool":"glob","args":{"pattern":"[ab].txt"}}`,
		`{"tool":"glob","args":{"pattern":"[!a]*.txt"}}`,
		`{"tool":"glob","args":{"pattern":"*.py","path":"sub"}}`,
		`{"tool":"glob","args":{"pattern":"../*"}}`,
		`{"tool":"glob","args":{"pattern":"/x"}}`,
		`{"tool":"glob","args":{}}`,
		`{"tool":"glob","args":{"pattern":"*"},"scan_limit":2}`,
		`{"tool":"grep","args":{"pattern":"secret"}}`,
		`{"tool":"grep","args":{"pattern":"x","path":"crlf.txt"}}`,
		`{"tool":"grep","args":{"pattern":"next"}}`,
		`{"tool":"grep","args":{"pattern":"nothing"},"scan_limit":3}`,
		`{"tool":"write_file","args":{"path":"new/deep/x.txt","content":"one"}}`,
		`{"tool":"write_file","args":{"path":"new/deep/x.txt","content":"two"}}`,
		`{"tool":"write_file","args":{"path":"a.txt/x","content":"y"}}`,
		`{"tool":"write_file","args":{"path":"sub","content":"y"}}`,
		`{"tool":"write_file","args":{"path":"w"}}`,
		`{"tool":"edit_file","args":{"path":"a.txt","old":"b","new":"B"}}`,
		`{"tool":"edit_file","args":{"path":"many.txt","old":"line","new":"x"}}`,
		`{"tool":"edit_file","args":{"path":"a.txt","old":"","new":"x"}}`,
		`{"tool":"edit_file","args":{"path":"missing","old":"a","new":"x"}}`,
		`{"tool":"edit_file","args":{"path":"bin","old":"a","new":"x"}}`,
		`{"tool":"read_file","args":{"path":"a.txt"}}`,
		// Confinement.
		`{"tool":"read_file","args":{"path":"../outside/secret.txt"}}`,
		`{"tool":"read_file","args":{"path":"<outside>/secret.txt"}}`,
		`{"tool":"write_file","args":{"path":"<outside>/new.txt","content":"x"}}`,
		`{"tool":"write_file","args":{"path":"sub/../../outside/new.txt","content":"x"}}`,
		`{"tool":"read_file","args":{"path":"junc/secret.txt"}}`,
		`{"tool":"write_file","args":{"path":"junc/new.txt","content":"x"}}`,
		`{"tool":"list_dir","args":{"path":"junc"}}`,
		`{"tool":"write_file","args":{"path":"dang","content":"x"}}`,
		`{"tool":"write_file","args":{"path":"dang/x.txt","content":"x"}}`,
		`{"tool":"read_file","args":{"path":"inj/b.py"}}`,
		`{"tool":"write_file","args":{"path":"inj/new.py","content":"x"}}`,
		`{"tool":"write_file","args":{"path":"gitj/config","content":"bad"}}`,
		`{"tool":"write_file","args":{"path":".git/config","content":"bad"}}`,
		`{"tool":"edit_file","args":{"path":".git/config","old":"original","new":"bad"}}`,
		`{"tool":"write_file","args":{"path":".GIT/hooks/pre-commit","content":"bad"}}`,
		`{"tool":"write_file","args":{"path":"a/../.git/x","content":"bad"}}`,
		`{"tool":"write_file","args":{"path":"x/.Orchestra/y","content":"bad"}}`,
		`{"tool":"write_file","args":{"path":"hard.txt","content":"bad"}}`,
		`{"tool":"edit_file","args":{"path":"hard.txt","old":"original","new":"bad"}}`,
		`{"tool":"glob","args":{"pattern":"**/*.txt"}}`,
		`{"tool":"grep","args":{"pattern":"b"}}`,
		`{"tool":"invented","args":{}}`,
	}
	if runtime.GOOS == "windows" {
		calls = append(calls,
			`{"tool":"write_file","args":{"path":"NUL","content":"x"}}`,
			`{"tool":"write_file","args":{"path":"sub/com1.txt","content":"x"}}`,
			`{"tool":"write_file","args":{"path":"a.txt:stream","content":"x"}}`,
			`{"tool":"read_file","args":{"path":"a.txt::$DATA"}}`,
			`{"tool":"read_file","args":{"path":"A.TXT"}}`,
			`{"tool":"read_file","args":{"path":"a.txt. "}}`,
			`{"tool":"write_file","args":{"path":"trail. ","content":"x"}}`,
			`{"tool":"write_file","args":{"path":".git. /x","content":"bad"}}`,
			`{"tool":"read_file","args":{"path":"\\\\?\\C:\\x"}}`,
			`{"tool":"read_file","args":{"path":"\\\\.\\NUL"}}`,
			`{"tool":"read_file","args":{"path":"\\??\\C:\\x"}}`,
			`{"tool":"read_file","args":{"path":"\\\\server\\share\\x"}}`,
			`{"tool":"read_file","args":{"path":"\\outside\\x"}}`,
			`{"tool":"read_file","args":{"path":"sub\\..\\a.txt"}}`,
		)
	}
	for i, c := range calls {
		calls[i] = strings.ReplaceAll(c, "<outside>", jsonInner(outside))
	}
	return calls
}

// TestFileToolsMatch runs the same file tool calls in two identical workspaces and
// compares the answers and what each left on disk, inside and outside the project.
func TestFileToolsMatch(t *testing.T) {
	ref, cand := toolTool(t, referenceToolsEnv), toolTool(t, candidateToolsEnv)
	for _, d := range compareFileTools(t, ref, cand, true) {
		t.Error(d)
	}
}

// compareFileTools returns the differences between the two tools. A tool that fails
// to run fails t.
func compareFileTools(t *testing.T, ref, cand string, log bool) []string {
	t.Helper()
	var answers, trees [2][]string
	for i, program := range []string{ref, cand} {
		base := t.TempDir()
		makeToolsWorkspace(t, base)
		calls := fileCalls(filepath.Join(base, "outside"))
		answers[i] = runToolTool(t, program, base, nil, calls, "files", filepath.Join(base, "root"))
		trees[i] = append(snapshotTree(t, filepath.Join(base, "root")), snapshotTree(t, filepath.Join(base, "outside"))...)
		if i == 0 && log {
			for j, call := range calls {
				t.Logf("%s\n  -> %s", call, answers[0][j])
			}
		}
	}
	var diffs []string
	calls := fileCalls("<outside>")
	for j := range answers[0] {
		if answers[0][j] != answers[1][j] {
			diffs = append(diffs, fmt.Sprintf("%s\nreference: %s\ncandidate: %s", calls[j], answers[0][j], answers[1][j]))
		}
	}
	if strings.Join(trees[0], "\n") != strings.Join(trees[1], "\n") {
		diffs = append(diffs, fmt.Sprintf("files on disk differ\nreference:\n%s\ncandidate:\n%s",
			strings.Join(trees[0], "\n"), strings.Join(trees[1], "\n")))
	}
	return diffs
}

// shellCall is one shell tool call: run is the helper command (the Go tool's helper
// mode and its arguments), or command is used as written.
type shellCall struct {
	run     string
	command string
	extra   string // more JSON members, starting with a comma
}

func shellCalls() []shellCall {
	pwd := "pwd"
	if runtime.GOOS == "windows" {
		pwd = "(Get-Location).Path"
	}
	return []shellCall{
		{run: "print 20"},
		{run: "print 20000"},
		{run: "print 300", extra: `,"limit":100`},
		{run: "exit 3"},
		{run: "bytes 61e2 82ac 62"},
		{run: "bytes 61ff62 c3"},
		{run: "env REVIEW_TEST_TOKEN review_lower_key REVIEW_APP_SECRET_X REVIEW_PAT REVIEW_PUBLIC PYTHONIOENCODING"},
		{run: "sleep 5", extra: `,"timeout":0.3`},
		{run: "sleep 5", extra: `,"timeout":2.5e-1`},
		{run: "print 1", extra: `,"timeout":"60"`},
		{run: "print 1", extra: `,"timeout":0`},
		{run: "print 1", extra: `,"timeout":-1`},
		{run: "print 1", extra: `,"timeout":600.5`},
		{run: "print 1", extra: `,"timeout":true`},
		{run: "print 1", extra: `,"timeout":null`},
		{run: "print 1", extra: `,"timeout":600`},
		{command: "   "},
		{command: pwd},
		{run: "launch m-timeout", extra: `,"timeout":1`},
		{run: "launch m-cancel", extra: `,"cancel":"output"`},
		{run: "sleep 5", extra: `,"cancel":"start"`},
	}
}

// shellCommandFor quotes the helper for the system shell, as a model would.
func shellCommandFor(helper string, c shellCall) string {
	if c.run == "" {
		return c.command
	}
	if runtime.GOOS == "windows" {
		return "& '" + strings.ReplaceAll(helper, "'", "''") + "' " + c.run
	}
	return "'" + strings.ReplaceAll(helper, "'", `'\''`) + "' " + c.run
}

// TestShellToolMatches runs the same commands with both tools and compares results,
// live text and errors, then checks that no grandchild outlived a timeout or cancel.
func TestShellToolMatches(t *testing.T) {
	ref, cand := toolTool(t, referenceToolsEnv), toolTool(t, candidateToolsEnv)
	for _, d := range compareShellTools(t, ref, cand) {
		t.Error(d)
	}
}

// compareShellTools returns the differences between the two tools, and any
// grandchild that outlived its command. A tool that fails to run fails t.
func compareShellTools(t *testing.T, ref, cand string) []string {
	t.Helper()
	helper := goToolTool(t)
	env := envWithout([]string{"REVIEW_TEST_TOKEN", "review_lower_key", "REVIEW_APP_SECRET_X", "REVIEW_PAT", "REVIEW_PUBLIC", "PYTHONIOENCODING"},
		"REVIEW_TEST_TOKEN=hidden", "review_lower_key=hidden", "REVIEW_APP_SECRET_X=hidden", "REVIEW_PAT=hidden",
		"REVIEW_PUBLIC=visible", "PYTHONIOENCODING=latin-1")
	var answers [2][]string
	var roots [2]string
	for i, program := range []string{ref, cand} {
		base := t.TempDir()
		roots[i] = filepath.Join(base, "root")
		if err := os.MkdirAll(roots[i], 0o755); err != nil {
			t.Fatal(err)
		}
		var calls []string
		for _, c := range shellCalls() {
			calls = append(calls, `{"command":"`+jsonInner(shellCommandFor(helper, c))+`"`+c.extra+`}`)
		}
		answers[i] = runToolTool(t, program, base, env, calls, "shell", roots[i])
	}
	var diffs []string
	for j, c := range shellCalls() {
		if answers[0][j] != answers[1][j] {
			diffs = append(diffs, fmt.Sprintf("%+v\nreference: %s\ncandidate: %s", c, answers[0][j], answers[1][j]))
		}
	}
	time.Sleep(markerWait)
	for i, root := range roots {
		for _, marker := range []string{"m-timeout", "m-cancel"} {
			if _, err := os.Stat(filepath.Join(root, marker+".started")); err != nil {
				diffs = append(diffs, fmt.Sprintf("tool %d: the %s grandchild never started", i, marker))
			}
			if _, err := os.Stat(filepath.Join(root, marker)); err == nil {
				diffs = append(diffs, fmt.Sprintf("tool %d: the %s grandchild outlived its command", i, marker))
			}
		}
	}
	return diffs
}

// TestToolPolicyAndSchemasMatch compares the permission policy and the tool schemas.
func TestToolPolicyAndSchemasMatch(t *testing.T) {
	ref, cand := toolTool(t, referenceToolsEnv), toolTool(t, candidateToolsEnv)
	var calls []string
	for _, mode := range []string{"read-only", "edit", "full", "invalid", "", "Edit"} {
		for _, tool := range []string{"read_file", "list_dir", "glob", "grep", "write_file", "edit_file", "run_command", "invented", ""} {
			calls = append(calls, fmt.Sprintf(`{"mode":%q,"tool":%q}`, mode, tool))
		}
	}
	base := t.TempDir()
	want := runToolTool(t, ref, base, nil, calls, "policy")
	got := runToolTool(t, cand, base, nil, calls, "policy")
	for j := range calls {
		if want[j] != got[j] {
			t.Errorf("%s\nreference: %s\ncandidate: %s", calls[j], want[j], got[j])
		}
	}
	schemas := [2][]byte{}
	for i, program := range []string{ref, cand} {
		out, err := exec.Command(program, "schemas").Output()
		if err != nil {
			t.Fatalf("%s schemas: %v", program, err)
		}
		schemas[i] = out
	}
	if !bytes.Equal(schemas[0], schemas[1]) {
		t.Errorf("schemas differ\nreference: %s\ncandidate: %s", schemas[0], schemas[1])
	}
}

// brokenTools are deliberate mistakes in the Go tools. Each must make the tool tests
// above fail, or a port with the same mistake would pass.
var brokenTools = []broken{
	{"the resolved path is not confined", "internal/tools/fs.go",
		"	if !isWithin(t.Root, target) {\n		return \"\", toolErr(\"Path leaves the project root\")",
		"	if false && !isWithin(t.Root, target) {\n		return \"\", toolErr(\"Path leaves the project root\")"},
	{"metadata writes are allowed", "internal/tools/fs.go",
		"if isProtectedPart(part) {", "if false && isProtectedPart(part) {"},
	{"hard links are writable", "internal/tools/fs.go",
		"err == nil && n > 1 {", "err == nil && n > 99 {"},
	{"the output is not capped", "internal/tools/shell.go",
		"	if limit <= 0 {\n		limit = DefaultOutputLimit", "	if limit <= 0 {\n		limit = 1 << 30"},
	{"secrets reach commands", "internal/tools/shell.go",
		`for _, part := range []string{"TOKEN", "SECRET", "PASSWORD"} {`, `for _, part := range []string{"PASSWORD"} {`},
	treeEscape(),
}

// treeEscape lets commands start outside their process tree, so stopping the tree
// misses them. (Only skipping the stop isn't enough on Windows: closing the job
// still kills what is in it.)
func treeEscape() broken {
	if runtime.GOOS == "windows" {
		return broken{"commands run outside their job", "internal/tools/shell_windows.go",
			"err = windows.AssignProcessToJobObject(job, process)", "err = nil"}
	}
	return broken{"commands run outside their process group", "internal/tools/shell_unix.go",
		"Setsid: true", "Setsid: false"}
}

// TestToolTestsCatchBrokenTools builds each broken Go tool and checks that comparing
// it with this checkout's tool finds a difference.
func TestToolTestsCatchBrokenTools(t *testing.T) {
	if os.Getenv(referenceToolsEnv) != "" || os.Getenv(candidateToolsEnv) != "" {
		t.Skip("broken builds are compared with this checkout's own tool")
	}
	if testing.Short() {
		t.Skip("builds several tools")
	}
	good := goToolTool(t)
	for _, b := range brokenTools {
		t.Run(b.name, func(t *testing.T) {
			bad := buildBrokenWith(t, b, buildToolTool)
			found := compareFileTools(t, good, bad, false)
			if len(found) == 0 {
				found = compareShellTools(t, good, bad)
			}
			if len(found) == 0 {
				t.Error("NOT CAUGHT: no tool scenario noticed this mistake")
				return
			}
			t.Logf("caught: %s", found[0])
		})
	}
}
