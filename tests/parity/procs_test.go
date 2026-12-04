package parity

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"testing"
	"time"
)

// Process tools are small test programs that find programs, start them and stop
// what they started, with the real code of one language (see proctool/main.go). Set
// these to the full paths of two tools to compare them. Without them, the Go tool is
// compared with itself.
const (
	referenceProcsEnv = "PARITY_REFERENCE_PROCS"
	candidateProcsEnv = "PARITY_CANDIDATE_PROCS"
)

const (
	// markerWait is how long the test waits after a tool reports, before it checks
	// that no grandchild wrote its marker. The grandchild writes it 2 seconds after
	// it starts (see proctool/main.go).
	markerWait = 4 * time.Second
	// procToolLimit is the longest one tool run may take. Stopping a tree may take up
	// to 10 seconds before it gives up.
	procToolLimit = 60 * time.Second
)

// newline is built from its code so that no editing tool can turn it into text.
var newline = string(rune(10))

var procToolOnce struct {
	sync.Once
	dir, path string
	err       error
}

func buildProcTool(out string, extra ...string) error {
	args := append([]string{"build", "-p", "2", "-o", out}, extra...)
	cmd := exec.Command("go", append(args, "./tests/parity/proctool")...)
	cmd.Dir = filepath.Join("..", "..")
	if text, err := cmd.CombinedOutput(); err != nil {
		return fmt.Errorf("go build proctool: %w\n%s", err, text)
	}
	return nil
}

func procTool(t *testing.T, env string) string {
	t.Helper()
	if path := os.Getenv(env); path != "" {
		if !filepath.IsAbs(path) {
			t.Fatalf("%s must be a full path, got %q", env, path)
		}
		return path
	}
	procToolOnce.Do(func() {
		procToolOnce.dir, procToolOnce.err = os.MkdirTemp("", "parity-proctool")
		if procToolOnce.err != nil {
			return
		}
		procToolOnce.path = filepath.Join(procToolOnce.dir, exeName("proctool"))
		procToolOnce.err = buildProcTool(procToolOnce.path)
	})
	if procToolOnce.err != nil {
		t.Fatal(procToolOnce.err)
	}
	return procToolOnce.path
}

// runProcTool runs one tool in dir with env (nil means this test's environment) and
// returns its stdout without the last line ending. A tool that fails or hangs fails
// the test.
func runProcTool(t *testing.T, program, dir string, env []string, args ...string) string {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), procToolLimit)
	defer cancel()
	cmd := exec.CommandContext(ctx, program, args...)
	cmd.Dir = dir
	cmd.Env = env
	var stderr strings.Builder
	cmd.Stderr = &stderr
	out, err := cmd.Output()
	if err != nil {
		t.Fatalf("%s %q: %v\nstdout: %s\nstderr: %s", filepath.Base(program), args, err, out, stderr.String())
	}
	return strings.TrimRight(string(out), "\r\n")
}

// envWithout returns this test's environment without the named variables (names are
// compared without case on Windows, as Windows does), plus extra.
func envWithout(names []string, extra ...string) []string {
	var env []string
	for _, kv := range os.Environ() {
		name, _, _ := strings.Cut(kv, "=")
		drop := false
		for _, n := range names {
			if name == n || (runtime.GOOS == "windows" && strings.EqualFold(name, n)) {
				drop = true
			}
		}
		if !drop {
			env = append(env, kv)
		}
	}
	return append(env, extra...)
}

func writeFile(t *testing.T, path, text string, mode os.FileMode) {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(text), mode); err != nil {
		t.Fatal(err)
	}
	// WriteFile keeps the mode of a file that already exists, and umask may remove bits.
	if err := os.Chmod(path, mode); err != nil {
		t.Fatal(err)
	}
}

// resolveCase is one program search. path lists PATH entries; "<root>" in an entry,
// and in want, stands for the scenario's folder. dir is the current folder, relative
// to it. want is "none" or "found <path>" with forward slashes.
type resolveCase struct {
	name, program string
	path          []string
	pathExt       *string // nil leaves PATHEXT unset (Windows only)
	dir           string
	extra         []string
	want          string
}

func text(s string) *string { return &s }

// resolveSetup makes the files the search cases look for.
func resolveSetup(t *testing.T, root string) {
	t.Helper()
	if runtime.GOOS == "windows" {
		for _, f := range []string{"bin/tool.exe", "bin/tool.cmd", "bin/both.exe", "work/here.exe", "work/both.exe"} {
			writeFile(t, filepath.Join(root, f), "made-up program "+f, 0o644)
		}
		if err := os.MkdirAll(filepath.Join(root, "bin", "folder.exe"), 0o755); err != nil {
			t.Fatal(err)
		}
		return
	}
	for _, f := range []string{"bin/tool", "other/noexec", "work/here"} {
		writeFile(t, filepath.Join(root, f), "#!/bin/sh"+newline+"exit 0"+newline, 0o755)
	}
	writeFile(t, filepath.Join(root, "bin", "noexec"), "#!/bin/sh"+newline+"exit 0"+newline, 0o644)
	if err := os.MkdirAll(filepath.Join(root, "bin", "folder"), 0o755); err != nil {
		t.Fatal(err)
	}
}

func resolveCases() []resolveCase {
	if runtime.GOOS == "windows" {
		return []resolveCase{
			{name: "PATHEXT unset uses .com .exe .bat .cmd", program: "tool", path: []string{"<root>/bin"}, dir: "work", want: "found <root>/bin/tool.exe"},
			{name: "PATHEXT order decides", program: "tool", path: []string{"<root>/bin"}, pathExt: text(".CMD;.EXE"), dir: "work", want: "found <root>/bin/tool.cmd"},
			{name: "PATHEXT entry without a dot", program: "tool", path: []string{"<root>/bin"}, pathExt: text("cmd"), dir: "work", want: "found <root>/bin/tool.cmd"},
			{name: "name with an extension", program: "tool.cmd", path: []string{"<root>/bin"}, dir: "work", want: "found <root>/bin/tool.cmd"},
			{name: "name keeps its case", program: "TOOL", path: []string{"<root>/bin"}, dir: "work", want: "found <root>/bin/TOOL.exe"},
			{name: "empty PATH entries are skipped", program: "tool", path: []string{"", "", "<root>/bin"}, dir: "work", want: "found <root>/bin/tool.exe"},
			{name: "missing program", program: "missing", path: []string{"<root>/bin"}, dir: "work", want: "none"},
			{name: "folders are not programs", program: "folder", path: []string{"<root>/bin"}, dir: "work", want: "none"},
			{name: "only in the current folder", program: "here", path: []string{"<root>/bin"}, dir: "work", want: "none"},
			{name: "current folder and PATH, same file", program: "here", path: []string{"<root>/bin", "<root>/work"}, dir: "work", want: "found <root>/work/here.exe"},
			{name: "current folder and PATH, different files", program: "both", path: []string{"<root>/bin"}, dir: "work", want: "none"},
			{name: "current folder search turned off", program: "both", path: []string{"<root>/bin"}, dir: "work", extra: []string{"NoDefaultCurrentDirectoryInExePath=1"}, want: "found <root>/bin/both.exe"},
			{name: "relative PATH entry", program: "tool", path: []string{"bin"}, dir: ".", want: "none"},
			{name: "name with a folder is checked as given", program: "bin/tool.cmd", path: nil, dir: ".", want: "found bin/tool.cmd"},
			{name: "empty name", program: "", path: []string{"<root>/bin"}, dir: "work", want: "none"},
			{name: "dot", program: ".", path: []string{"<root>/bin"}, dir: "work", want: "none"},
			{name: "dot dot", program: "..", path: []string{"<root>/bin"}, dir: "work", want: "none"},
		}
	}
	return []resolveCase{
		{name: "found on PATH", program: "tool", path: []string{"<root>/bin"}, dir: "work", want: "found <root>/bin/tool"},
		{name: "a file we may not run is skipped", program: "noexec", path: []string{"<root>/bin", "<root>/other"}, dir: "work", want: "found <root>/other/noexec"},
		{name: "missing program", program: "missing", path: []string{"<root>/bin"}, dir: "work", want: "none"},
		{name: "folders are not programs", program: "folder", path: []string{"<root>/bin"}, dir: "work", want: "none"},
		{name: "empty PATH entry means the current folder", program: "here", path: []string{"<root>/bin", ""}, dir: "work", want: "none"},
		{name: "relative PATH entry", program: "tool", path: []string{"bin"}, dir: ".", want: "none"},
		{name: "name with a slash is checked as given", program: "./work/here", path: nil, dir: ".", want: "found ./work/here"},
		{name: "empty name", program: "", path: []string{"<root>/bin"}, dir: "work", want: "none"},
		{name: "dot", program: ".", path: []string{"<root>/bin"}, dir: "work", want: "none"},
		{name: "dot dot", program: "..", path: []string{"<root>/bin"}, dir: "work", want: "none"},
	}
}

// TestProgramSearchMatches compares how the two tools find a program, the way
// runner.Resolve (exec.LookPath) does, including its rules against running a program
// from the current folder by accident.
func TestProgramSearchMatches(t *testing.T) {
	ref, cand := procTool(t, referenceProcsEnv), procTool(t, candidateProcsEnv)
	root := t.TempDir()
	resolveSetup(t, root)
	for _, c := range resolveCases() {
		t.Run(c.name, func(t *testing.T) {
			entries := make([]string, len(c.path))
			for i, p := range c.path {
				entries[i] = filepath.FromSlash(strings.ReplaceAll(p, "<root>", filepath.ToSlash(root)))
			}
			extra := append([]string{"PATH=" + strings.Join(entries, string(os.PathListSeparator))}, c.extra...)
			if c.pathExt != nil {
				extra = append(extra, "PATHEXT="+*c.pathExt)
			}
			env := envWithout([]string{"PATH", "PATHEXT", "NoDefaultCurrentDirectoryInExePath"}, extra...)
			dir := filepath.Join(root, filepath.FromSlash(c.dir))
			got := map[string]string{}
			for name, program := range map[string]string{"reference": ref, "candidate": cand} {
				out := runProcTool(t, program, dir, env, "resolve", c.program)
				got[name] = strings.ReplaceAll(filepath.ToSlash(out), filepath.ToSlash(root), "<root>")
			}
			if got["reference"] != c.want {
				t.Errorf("reference: got %q, want %q", got["reference"], c.want)
			}
			if got["candidate"] != got["reference"] {
				t.Errorf("candidate differs: got %q, reference %q", got["candidate"], got["reference"])
			}
		})
	}
}

// TestShimGuardMatches compares the guard against arguments that cmd.exe would read
// as syntax when the program is a .cmd or .bat file (npm installs agent CLIs as
// .cmd files). The guard runs on every system, so this runs everywhere.
func TestShimGuardMatches(t *testing.T) {
	ref, cand := procTool(t, referenceProcsEnv), procTool(t, candidateProcsEnv)
	root := t.TempDir()
	script := "@exit /b 0" + newline
	if runtime.GOOS != "windows" {
		script = "#!/bin/sh" + newline + "exit 0" + newline
	}
	runCmd := filepath.Join(root, "run.cmd")
	runBat := filepath.Join(root, "RUN2.BAT")
	writeFile(t, runCmd, script, 0o755)
	writeFile(t, runBat, script, 0o755)
	refused := func(arg, program string) string {
		return fmt.Sprintf("error: refusing to pass %q to %s: argument would be interpreted by cmd.exe; send text like this on stdin instead", arg, program)
	}
	type shimCase struct {
		name    string
		argv    []string
		want    string
		wantSet bool
	}
	cases := []shimCase{
		{"plain words", []string{runCmd, "plain words", "--flag=1"}, "ok", true},
		{"ampersand", []string{runCmd, "a&b"}, refused("a&b", "run.cmd"), true},
		{"percent", []string{runCmd, "100%"}, refused("100%", "run.cmd"), true},
		{"quote", []string{runCmd, `say "hi"`}, refused(`say "hi"`, "run.cmd"), true},
		{"new line", []string{runCmd, "line" + newline + "break"}, refused("line"+newline+"break", "run.cmd"), true},
		{"bang", []string{runCmd, "bang!"}, refused("bang!", "run.cmd"), true},
		{"pipe", []string{runCmd, "ok", "a|b"}, refused("a|b", "run.cmd"), true},
		{"angle brackets", []string{runCmd, "<in>"}, refused("<in>", "run.cmd"), true},
		{"caret", []string{runCmd, "^"}, refused("^", "run.cmd"), true},
		{"upper-case .BAT", []string{runBat, "a&b"}, refused("a&b", "RUN2.BAT"), true},
		{"not a .cmd file", []string{ref, "noop", "a&b", "100%"}, "ok", true},
	}
	if runtime.GOOS == "windows" {
		// Windows drops trailing spaces, dots and "." segments, so each of these names
		// runs run.cmd through cmd.exe (Go: TestStreamGuardSeesCmdShimsWithTrailingSpacesOrDots).
		// Built by hand: filepath.Join would clean the name.
		sep := string(filepath.Separator)
		for _, name := range []struct{ path, program string }{
			{"run.cmd ", "run.cmd"},
			{"run.cmd.", "run.cmd"},
			{"RUN.CMD . .", "RUN.CMD"},
			{"run.cmd" + sep + ".", "run.cmd"},
			{"run.cmd/./.", "run.cmd"},
			{"run.cmd ." + sep + ".", "run.cmd"},
		} {
			cases = append(cases, shimCase{fmt.Sprintf("opened as %q", name.path), []string{root + sep + name.path, "a&b"}, refused("a&b", name.program), true})
		}
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			got := map[string]string{}
			for name, program := range map[string]string{"reference": ref, "candidate": cand} {
				got[name] = runProcTool(t, program, root, nil, append([]string{"start"}, c.argv...)...)
			}
			if got["reference"] != c.want {
				t.Errorf("reference: got %q, want %q", got["reference"], c.want)
			}
			if got["candidate"] != got["reference"] {
				t.Errorf("candidate differs: got %q, reference %q", got["candidate"], got["reference"])
			}
		})
	}
}

// TestStoppingEndsTheWholeTree starts a child that starts a grandchild, then stops
// the group: while the child still runs ("kill"), and after the child has exited and
// left the grandchild running ("leftover"). Each tool must report "stopped", and the
// grandchild must never write its marker. A control run first proves that the
// grandchild really outlives its parent when nothing stops it.
func TestStoppingEndsTheWholeTree(t *testing.T) {
	ref, cand := procTool(t, referenceProcsEnv), procTool(t, candidateProcsEnv)
	helper := ref // the helper modes only use the standard library
	t.Run("control", func(t *testing.T) {
		t.Parallel()
		marker := filepath.Join(t.TempDir(), "marker")
		if out := runProcTool(t, helper, filepath.Dir(marker), nil, "child", marker, "exit"); out != "ready" {
			t.Fatalf("child printed %q, want ready", out)
		}
		time.Sleep(markerWait)
		if _, err := os.Stat(marker); err != nil {
			t.Fatalf("with nothing stopping it, the grandchild did not write its marker (%v): this test could not see a leak", err)
		}
	})
	for _, mode := range []string{"kill", "leftover"} {
		for name, program := range map[string]string{"reference": ref, "candidate": cand} {
			t.Run(mode+"/"+name, func(t *testing.T) {
				t.Parallel()
				marker := filepath.Join(t.TempDir(), "marker")
				// The tool keeps its group open until its stdin closes, so the check below
				// runs before closing a Windows job could end what a broken stop left.
				out, release := runHoldingGroup(t, program, filepath.Dir(marker), "tree", mode, helper, marker)
				defer release()
				if out != "stopped" {
					t.Fatalf("got %q, want stopped", out)
				}
				if _, err := os.Stat(marker + ".started"); err != nil {
					t.Fatalf("the grandchild never started: %v", err)
				}
				time.Sleep(markerWait)
				_, err := os.Stat(marker)
				if err == nil {
					t.Fatal("the grandchild kept running and wrote its marker")
				}
				if !errors.Is(err, os.ErrNotExist) {
					t.Fatal(err)
				}
			})
		}
	}
}

// runHoldingGroup starts a tool, returns its first stdout line, and a release function
// that closes its stdin and waits for it to exit.
func runHoldingGroup(t *testing.T, program, dir string, args ...string) (string, func()) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), procToolLimit)
	cmd := exec.CommandContext(ctx, program, args...)
	cmd.Dir = dir
	stdin, err := cmd.StdinPipe()
	if err != nil {
		cancel()
		t.Fatal(err)
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		cancel()
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		cancel()
		t.Fatal(err)
	}
	release := func() {
		stdin.Close()
		if err := cmd.Wait(); err != nil {
			t.Errorf("%s %q: %v", filepath.Base(program), args, err)
		}
		cancel()
	}
	line, err := bufio.NewReader(stdout).ReadString(newline[0])
	if err != nil {
		release()
		t.Fatalf("%s %q printed no line: %v", filepath.Base(program), args, err)
	}
	return strings.TrimRight(line, string(rune(13))+newline), release
}
