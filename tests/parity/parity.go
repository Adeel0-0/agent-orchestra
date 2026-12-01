// Package parity compares two Orchestra programs from the outside: the reference (Go)
// and a candidate (later, Rust). It runs the same commands with both, each in its own
// temporary folder, and compares exit codes, output and every file they write.
//
// Two rules keep the result honest:
//
//   - Only values that must differ between runs (ids, times, process ids and the
//     temporary folder) are replaced, and only after checking them. Everything else
//     must match byte for byte. There is no list of accepted differences.
//   - A suite that cannot fail proves nothing, so judge_test.go also runs it on
//     deliberately broken builds of the reference and requires it to catch each one.
package parity

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"hash/fnv"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
	"time"
)

// stepTimeout bounds one command, so a candidate that hangs fails instead.
const stepTimeout = 30 * time.Second

// Scenario is a starting folder and the commands to run in it, in order.
type Scenario struct {
	Name  string
	Files map[string]string // relative path -> contents
	Git   bool              // make the folder a repository with one fixed commit
	Steps [][]string
}

// Result is everything one step did that a user or another program could see.
type Result struct {
	Exit   int
	Stdout string
	Stderr string
	Files  map[string]string // relative path -> contents, after the step
}

// safeCommands are the only commands the suite runs. The others can reach the real
// keyring, agent CLIs, the user's app data, the Start menu or a Git remote.
var safeCommands = map[string]bool{"init": true, "status": true, "claim": true, "release": true, "emit": true}

// Pick chooses the program for a step, so two programs can take turns in one folder.
type Pick func(step int) string

// Always uses one program for every step.
func Always(program string) Pick { return func(int) string { return program } }

// Alternate uses first for even steps (starting with 0) and second for odd ones.
func Alternate(first, second string) Pick {
	return func(step int) string {
		if step%2 == 0 {
			return first
		}
		return second
	}
}

// Run executes a scenario in a new folder below base and returns one normalized
// result per step.
func Run(s Scenario, pick Pick, base string) ([]Result, error) {
	root, err := newWorkspace(s, base)
	if err != nil {
		return nil, err
	}
	norm := newNormalizer(root)
	var results []Result
	for i, args := range s.Steps {
		norm.begin()
		out, err := execute(pick(i), root, args)
		if err != nil {
			return nil, fmt.Errorf("%s, step %d: %w", s.Name, i, err)
		}
		norm.end(out.pid)
		files, err := snapshot(root)
		if err != nil {
			return nil, err
		}
		results = append(results, norm.result(out, files))
	}
	return results, nil
}

func newWorkspace(s Scenario, base string) (string, error) {
	root, err := os.MkdirTemp(base, "work")
	if err != nil {
		return "", err
	}
	for name, text := range s.Files {
		path := filepath.Join(root, filepath.FromSlash(name))
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			return "", err
		}
		if err := os.WriteFile(path, []byte(text), 0o644); err != nil {
			return "", err
		}
	}
	if !s.Git {
		return root, nil
	}
	for _, args := range [][]string{
		{"init", "-q", "-b", "main"},
		{"add", "-A"},
		{"commit", "-q", "--allow-empty", "-m", "first"},
	} {
		cmd := exec.Command("git", append([]string{"-c", "core.autocrlf=false"}, args...)...)
		cmd.Dir = root
		cmd.Env = environment(root)
		if out, err := cmd.CombinedOutput(); err != nil {
			return "", fmt.Errorf("git %v: %w: %s", args, err, out)
		}
	}
	return root, nil
}

// environment is the parent environment without Orchestra, Git and home settings. The
// home folder points into base, so a mistake cannot touch the user's own files. Fixed
// Git names and dates give every run the same commit id.
func environment(root string) []string {
	home := filepath.Join(filepath.Dir(root), "home")
	var env []string
	for _, kv := range os.Environ() {
		key := strings.ToUpper(strings.SplitN(kv, "=", 2)[0])
		switch {
		case strings.HasPrefix(key, "ORCHESTRA_"), strings.HasPrefix(key, "GIT_"),
			key == "HOME", key == "USERPROFILE", key == "XDG_CONFIG_HOME":
			continue
		}
		env = append(env, kv)
	}
	return append(env,
		"HOME="+home, "USERPROFILE="+home, "XDG_CONFIG_HOME="+home,
		"GIT_CONFIG_NOSYSTEM=1", "GIT_CEILING_DIRECTORIES="+filepath.Dir(root),
		"GIT_AUTHOR_NAME=Parity", "GIT_AUTHOR_EMAIL=parity@example.invalid", "GIT_AUTHOR_DATE=2026-01-02T03:04:05Z",
		"GIT_COMMITTER_NAME=Parity", "GIT_COMMITTER_EMAIL=parity@example.invalid", "GIT_COMMITTER_DATE=2026-01-02T03:04:05Z")
}

// running limits how many programs run at once, so the suite does not slow down other
// tests running at the same time. It is above the 2 programs a race needs.
var running = make(chan struct{}, 4)

type output struct {
	pid            int
	exit           int
	stdout, stderr string
}

func execute(program, root string, args []string) (output, error) {
	if len(args) == 0 || !safeCommands[args[0]] {
		return output{}, fmt.Errorf("refusing to run %q: it is not on the list of safe commands", args)
	}
	running <- struct{}{}
	defer func() { <-running }()
	ctx, cancel := context.WithTimeout(context.Background(), stepTimeout)
	defer cancel()
	cmd := exec.CommandContext(ctx, program, args...)
	cmd.Dir = root
	cmd.Env = environment(root)
	cmd.WaitDelay = time.Second
	var stdout, stderr bytes.Buffer
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	err := cmd.Run()
	if ctx.Err() != nil {
		return output{}, fmt.Errorf("%v did not finish within %s", args, stepTimeout)
	}
	var exit *exec.ExitError
	if err != nil && !errors.As(err, &exit) {
		return output{}, err
	}
	return output{pid: cmd.Process.Pid, exit: cmd.ProcessState.ExitCode(), stdout: stdout.String(), stderr: stderr.String()}, nil
}

// snapshot reads every file below root, except Git's own. Empty folders count too.
func snapshot(root string) (map[string]string, error) {
	files := map[string]string{}
	err := filepath.WalkDir(root, func(path string, entry fs.DirEntry, err error) error {
		if err != nil || path == root {
			return err
		}
		rel, err := filepath.Rel(root, path)
		if err != nil {
			return err
		}
		name := filepath.ToSlash(rel)
		if entry.IsDir() {
			if name == ".git" {
				return filepath.SkipDir
			}
			files[name+"/"] = ""
			return nil
		}
		data, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		files[name] = string(data)
		return nil
	})
	return files, err
}

// Difference says where two results differ, without any of their text. The reference
// and candidate text is kept only for Detail.
type Difference struct {
	Scenario        string
	Step            int
	Part            string // "exit", "stdout", "stderr", "file <name>" or "steps"
	Offset          int    // first byte that differs
	RefLen, CandLen int

	ref, cand string
}

// Fingerprint groups differences that probably have the same cause. Like String, it
// contains no text, so a report is safe to share even if a scenario used real data.
func (d Difference) Fingerprint() string {
	h := fnv.New32a()
	fmt.Fprintf(h, "%s|%d|%d", d.Part, d.Offset, d.CandLen-d.RefLen)
	return fmt.Sprintf("%08x", h.Sum32())
}

func (d Difference) String() string {
	return fmt.Sprintf("[%s] %s, step %d, %s: first difference at byte %d (reference %d bytes, candidate %d)",
		d.Fingerprint(), d.Scenario, d.Step, d.Part, d.Offset, d.RefLen, d.CandLen)
}

// Detail shows the text around the first difference. Use it only with synthetic data.
func (d Difference) Detail() string {
	around := func(s string) string {
		return fmt.Sprintf("%q", s[max(0, min(d.Offset, len(s))-30):min(len(s), d.Offset+60)])
	}
	return "  reference: " + around(d.ref) + "\n  candidate: " + around(d.cand)
}

// Compare returns every difference between the reference's and candidate's results.
func Compare(scenario string, ref, cand []Result) []Difference {
	var diffs []Difference
	add := func(step int, part, a, b string) {
		if a == b {
			return
		}
		offset := 0
		for offset < min(len(a), len(b)) && a[offset] == b[offset] {
			offset++
		}
		diffs = append(diffs, Difference{Scenario: scenario, Step: step, Part: part,
			Offset: offset, RefLen: len(a), CandLen: len(b), ref: a, cand: b})
	}
	add(0, "steps", fmt.Sprint(len(ref)), fmt.Sprint(len(cand)))
	for i := 0; i < min(len(ref), len(cand)); i++ {
		add(i, "exit", fmt.Sprint(ref[i].Exit), fmt.Sprint(cand[i].Exit))
		add(i, "stdout", ref[i].Stdout, cand[i].Stdout)
		add(i, "stderr", ref[i].Stderr, cand[i].Stderr)
		for _, name := range fileNames(ref[i].Files, cand[i].Files) {
			a, inRef := ref[i].Files[name]
			b, inCand := cand[i].Files[name]
			// "present"/"missing" keeps an empty file different from no file.
			add(i, "file "+name, presence(inRef)+a, presence(inCand)+b)
		}
	}
	return diffs
}

func presence(ok bool) string {
	if ok {
		return "present:"
	}
	return "missing:"
}

func fileNames(a, b map[string]string) []string {
	var names []string
	for name := range a {
		names = append(names, name)
	}
	for name := range b {
		if _, ok := a[name]; !ok {
			names = append(names, name)
		}
	}
	sort.Strings(names)
	return names
}

// Report lists differences by fingerprint, the most common first. showText adds one
// example of each group's text.
func Report(diffs []Difference, showText bool) string {
	groups := map[string][]Difference{}
	for _, d := range diffs {
		groups[d.Fingerprint()] = append(groups[d.Fingerprint()], d)
	}
	var keys []string
	for key := range groups {
		keys = append(keys, key)
	}
	sort.Slice(keys, func(i, j int) bool {
		if a, b := len(groups[keys[i]]), len(groups[keys[j]]); a != b {
			return a > b
		}
		return keys[i] < keys[j]
	})
	var b strings.Builder
	fmt.Fprintf(&b, "%d differences in %d groups\n", len(diffs), len(keys))
	for _, key := range keys {
		fmt.Fprintf(&b, "%d x %s\n", len(groups[key]), groups[key][0])
		if showText {
			fmt.Fprintln(&b, groups[key][0].Detail())
		}
	}
	return b.String()
}
