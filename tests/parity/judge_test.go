package parity

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
)

// broken is one deliberate mistake, of a kind a port could easily make.
type broken struct {
	name, file, old, new string
}

var brokenBuilds = []broken{
	{"JSON has no space after a colon", "internal/pyjson/pyjson.go",
		"case !inString && (c == ',' || c == ':'):", "case !inString && c == ',':"},
	{"non-ASCII text is escaped in upper case", "internal/pyjson/pyjson.go",
		"return append(out, fmt.Sprintf(`\\u%04x`, r)...)", "return append(out, fmt.Sprintf(`\\u%04X`, r)...)"},
	{"HTML characters are escaped", "internal/pyjson/pyjson.go",
		"enc.SetEscapeHTML(false)", "enc.SetEscapeHTML(true)"},
	{"an empty list is written as null", "internal/config/config.go",
		`MainBranch: "main", SyncBranches: []string{},`, `MainBranch: "main", SyncBranches: nil,`},
	{"auto_push is off by default", "internal/config/config.go",
		"AutoCommit: true, AutoPush: true,", "AutoCommit: true, AutoPush: false,"},
	{"unknown event types are kept", "internal/model/model.go",
		"	return CustomEvent\n}", "	return EventType(s)\n}"},
	{"an expired lock still blocks", "internal/bus/lock.go",
		"if now < model.LockExpiresAt(current) &&", "if now > 0 &&"},
	{"the lease length is ignored", "internal/bus/lock.go",
		"ExpiresAt: now + float64(leaseSeconds)", "ExpiresAt: now + 1800 + 0*float64(leaseSeconds)"},
	{"anyone can release the lock", "internal/bus/lock.go",
		`current != nil && !force && agentID != ""`, `current != nil && !force && agentID == "-"`},
	{"a failed release exits with 0", "cmd/orchestra/main.go",
		"holder, asked)\n		return 1", "holder, asked)\n		return 0"},
	{"a usage error exits with 1", "cmd/orchestra/main.go",
		"c.usage, c.name, err)\n			return 2", "c.usage, c.name, err)\n			return 1"},
	{"latest_event.json is never updated", "internal/bus/bus.go",
		"os.Rename(tmp, b.LatestEvent)", "os.Remove(tmp)"},
	{"event ids are not random", "internal/model/model.go",
		`return "evt_" + RandomHex(6)`, `return "evt_000000000000"`},
	{"times are in milliseconds", "internal/model/model.go",
		"return float64(time.Now().UnixNano()) / 1e9", "return float64(time.Now().UnixNano()) / 1e6"},
}

func skipWithoutOwnBuild(t *testing.T) {
	t.Helper()
	if os.Getenv(referenceEnv) != "" {
		t.Skip("broken builds come from this checkout, so they are only compared with its own program")
	}
}

// buildBroken builds the reference with one mistake, without changing the checkout.
func buildBroken(t *testing.T, b broken) string {
	t.Helper()
	return buildBrokenWith(t, b, build)
}

// buildBrokenWith builds one program with the mistake, using build (or buildLocker).
func buildBrokenWith(t *testing.T, b broken, build func(out string, extra ...string) error) string {
	t.Helper()
	dir := t.TempDir()
	original, err := filepath.Abs(filepath.Join("..", "..", filepath.FromSlash(b.file)))
	if err != nil {
		t.Fatal(err)
	}
	data, err := os.ReadFile(original)
	if err != nil {
		t.Fatal(err)
	}
	source := strings.ReplaceAll(string(data), "\r\n", "\n")
	if !strings.Contains(source, b.old) {
		t.Fatalf("%s no longer contains %q: update this broken build", b.file, b.old)
	}
	changed := filepath.Join(dir, "changed.go")
	overlay, _ := json.Marshal(map[string]any{"Replace": map[string]string{original: changed}})
	overlayFile := filepath.Join(dir, "overlay.json")
	for path, text := range map[string]string{changed: strings.ReplaceAll(source, b.old, b.new), overlayFile: string(overlay)} {
		if err := os.WriteFile(path, []byte(text), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	out := filepath.Join(dir, exeName("broken"))
	if err := build(out, "-overlay", overlayFile); err != nil {
		t.Fatal(err)
	}
	return out
}

// The suite must catch every broken build. If one is missed, add a scenario: a port
// with the same mistake would pass too.
func TestSuiteCatchesBrokenBuilds(t *testing.T) {
	skipWithoutOwnBuild(t)
	// The reference always gives the same results, so run it only once.
	scenarios, want := Scenarios(), map[string][]Result{}
	var mu sync.Mutex
	ref, base := program(t, referenceEnv), t.TempDir()
	if _, err := firstResult(scenarios, func(s Scenario) (bool, error) {
		results, err := Run(s, Always(ref), base)
		mu.Lock()
		defer mu.Unlock()
		want[s.Name] = results
		return false, err
	}); err != nil {
		t.Fatal(err)
	}
	for _, b := range brokenBuilds {
		// One at a time: `go test ./...` runs other packages meanwhile, and some of their
		// tests have short time limits that many builds at once could break.
		t.Run(b.name, func(t *testing.T) {
			bad, base := buildBroken(t, b), t.TempDir()
			var mu sync.Mutex
			var found *Difference
			caught, err := firstResult(scenarios, func(s Scenario) (bool, error) {
				got, err := Run(s, Always(bad), base)
				if err != nil {
					return false, err
				}
				diffs := Compare(s.Name, want[s.Name], got)
				if len(diffs) == 0 {
					return false, nil
				}
				mu.Lock()
				defer mu.Unlock()
				found = &diffs[0]
				return true, nil
			})
			switch {
			case err != nil:
				// A failure to run is not proof that the comparison noticed the mistake.
				t.Fatal(err)
			case !caught:
				t.Error("NOT CAUGHT: no scenario noticed this mistake")
			default:
				t.Logf("caught: %s", *found)
			}
		})
	}
}

// firstResult calls f for the scenarios, a few at a time, until one call returns true
// or an error. It returns after every call that started has finished.
func firstResult(scenarios []Scenario, f func(Scenario) (bool, error)) (bool, error) {
	var next atomic.Int64
	var stop, hit atomic.Bool
	errs := make([]error, cap(running))
	var wg sync.WaitGroup
	for w := range errs {
		wg.Add(1)
		go func(w int) {
			defer wg.Done()
			for !stop.Load() {
				i := int(next.Add(1)) - 1
				if i >= len(scenarios) {
					return
				}
				ok, err := f(scenarios[i])
				if ok {
					hit.Store(true)
				}
				if ok || err != nil {
					errs[w] = err
					stop.Store(true)
				}
			}
		}(w)
	}
	wg.Wait()
	return hit.Load(), errors.Join(errs...)
}

// A program that does not take the guard lock can still look right in every scenario,
// so the guard test itself has to notice it.
func TestGuardCheckCatchesAMissingLock(t *testing.T) {
	skipWithoutOwnBuild(t)
	bad := buildBroken(t, broken{"no guard lock", "internal/bus/lock.go",
		"unlock, err := lockGuardFile(f)", "unlock, err := func() error { return nil }, error(nil)"})
	if err := waitsForGuard(t, bad); err == nil {
		t.Fatal("NOT CAUGHT: a program without the guard lock passed")
	}
}

// ---- the parts of the suite itself

func TestCompareFindsEveryKindOfDifference(t *testing.T) {
	base := Result{Exit: 0, Stdout: "out", Stderr: "err", Files: map[string]string{"a": "text", "empty": ""}}
	change := func(f func(r *Result)) []Result {
		r := base
		r.Files = map[string]string{"a": "text", "empty": ""}
		f(&r)
		return []Result{r}
	}
	cases := map[string][]Result{
		"exit":       change(func(r *Result) { r.Exit = 1 }),
		"stdout":     change(func(r *Result) { r.Stdout = "out\n" }),
		"stderr":     change(func(r *Result) { r.Stderr = "" }),
		"file a":     change(func(r *Result) { r.Files["a"] = "tExt" }),
		"file empty": change(func(r *Result) { delete(r.Files, "empty") }),
		"file extra": change(func(r *Result) { r.Files["extra"] = "" }),
		"steps":      {},
	}
	for part, cand := range cases {
		diffs := Compare("s", []Result{base}, cand)
		if len(diffs) != 1 || diffs[0].Part != part {
			t.Errorf("%s: found %v", part, diffs)
		}
	}
	if diffs := Compare("s", []Result{base}, []Result{base}); len(diffs) != 0 {
		t.Errorf("equal results differ: %v", diffs)
	}
}

func TestReportsGroupDifferencesAndLeaveOutTheirText(t *testing.T) {
	var diffs []Difference
	for i := 0; i < 3; i++ {
		diffs = append(diffs, Compare(fmt.Sprintf("s%d", i), []Result{{Stdout: "same SECRET-A"}}, []Result{{Stdout: "same SECRET-B"}})...)
	}
	diffs = append(diffs, Compare("other", []Result{{Exit: 0}}, []Result{{Exit: 2}})...)
	report := Report(diffs, false)
	if !strings.HasPrefix(report, "4 differences in 2 groups\n3 x ") {
		t.Errorf("report: %s", report)
	}
	if strings.Contains(report, "SECRET") {
		t.Errorf("the report contains text: %s", report)
	}
	if !strings.Contains(Report(diffs, true), "SECRET-B") {
		t.Error("the detailed report has no text")
	}
}

func TestOnlyCheckedValuesAreReplaced(t *testing.T) {
	n := newNormalizer(t.TempDir())
	n.begin()
	now := unixNow()
	n.end(4321)
	number := func(f float64) string { return fmt.Sprintf("%.6f", f) }
	lease := func(claimed, length float64) string {
		return `"claimed_at": ` + number(claimed) + `, "expires_at": ` + number(claimed+length)
	}
	unchanged := []string{
		`"timestamp": 1000000000.5`,
		`"timestamp": ` + number(now+60),
		`"timestamp": ` + number(now*1000),
		`"timestamp": "` + number(now) + `"`,
		`"timestamp":` + number(now),
		fmt.Sprintf(`"timestamp": %e`, now),
		lease(now-3600, 60),
		`"pid": 4322`, `"pid": "4321"`,
		`evt_0123456789AB`, `evt_0123456789`, `evt_0123456789abcd`,
	}
	for _, text := range unchanged {
		if got := n.text(text); got != text {
			t.Errorf("%s was replaced with %s", text, got)
		}
	}
	changed := map[string]string{
		`"timestamp": ` + number(now):           `"timestamp": <now>`,
		lease(now, 60):                          `"claimed_at": <now>, "expires_at": <now+60>`,
		lease(now, 1800):                        `"claimed_at": <now>, "expires_at": <now+1800>`,
		`"pid": 4321`:                           `"pid": <pid>`,
		`evt_0123456789ab evt_0123456789ab`:     `<event-1> <event-1>`,
		filepath.Join(n.root, "orchestra.json"): `<root>` + string(filepath.Separator) + `orchestra.json`,
	}
	for text, want := range changed {
		if got := n.text(text); got != want {
			t.Errorf("%s became %s, want %s", text, got, want)
		}
	}
	if got := n.text(`evt_ffffffffffff evt_0123456789ab`); got != "<event-2> <event-1>" {
		t.Errorf("event ids became %s", got)
	}
}

func TestUnsafeCommandsAreRefused(t *testing.T) {
	// The program does not exist: each command must be refused before it could start.
	for _, args := range [][]string{nil, {}, {"ui"}, {"chat", "hi"}, {"openrouter-key"}, {"start"}, {"shortcut"}, {"run", "x"}, {"--version"}} {
		_, err := execute(filepath.Join(t.TempDir(), "missing"), t.TempDir(), args)
		if err == nil || !strings.Contains(err.Error(), "refusing") {
			t.Errorf("%v: %v", args, err)
		}
	}
}

// Every scenario must really do something, so a broken setup cannot make it pass.
func TestScenariosAreMeaningful(t *testing.T) {
	ref := program(t, referenceEnv)
	names := map[string]bool{}
	for _, s := range Scenarios() {
		if names[s.Name] || len(s.Steps) == 0 {
			t.Errorf("%q is repeated or has no steps", s.Name)
		}
		names[s.Name] = true
		t.Run(s.Name, func(t *testing.T) {
			t.Parallel()
			for i, r := range mustRun(t, s, Always(ref)) {
				if r.Stdout == "" && r.Stderr == "" {
					t.Errorf("step %d (%v) printed nothing", i, s.Steps[i])
				}
				if s.Git && s.Steps[i][0] == "status" && !strings.Contains(strings.ToLower(r.Stdout), "branch") {
					t.Errorf("step %d did not see the Git repository: %s", i, r.Stdout)
				}
			}
		})
	}
}

// brokenLockers are mistakes a lock holder (and so a Rust port of a lock) could make.
var brokenLockers = []broken{
	{"the guard lock is never taken", "internal/bus/lock.go",
		"unlock, err := lockGuardFile(f)", "unlock, err := func() error { return nil }, error(nil)"},
	// On Windows, the other holder's lock also stops server.lock from being read, so a
	// mistake that only ignores a failed lock would look right there. This one leaves
	// out the lock completely, which every system catches.
	{"the server lock is never taken", "internal/app/store.go",
		"if err := lockServerFile(f); err != nil {", "if err := error(nil); err != nil {"},
	{"server.lock gets the wrong first byte", "internal/app/store.go",
		`f.WriteAt([]byte("0"), 0)`, `f.WriteAt([]byte("1"), 0)`},
	sharedDaemonLock(),
}

// sharedDaemonLock is a daemon lock taken as shared instead of exclusive: it still
// shuts out an exclusive holder of the other language, so only two copies of the
// candidate catch it.
func sharedDaemonLock() broken {
	if runtime.GOOS == "windows" {
		return broken{"the daemon lock is shared", "internal/bus/guard_windows.go",
			"windows.LOCKFILE_EXCLUSIVE_LOCK|windows.LOCKFILE_FAIL_IMMEDIATELY, 0, 1, 0, new(windows.Overlapped))",
			"windows.LOCKFILE_FAIL_IMMEDIATELY, 0, 1, 0, new(windows.Overlapped))"}
	}
	return broken{"the daemon lock is shared", "internal/bus/guard_unix.go",
		"unix.LOCK_EX|unix.LOCK_NB", "unix.LOCK_SH|unix.LOCK_NB"}
}

// lockTests are the tests that compare two lock holders.
const lockTests = "^(TestOnlyOneProgramHoldsTheGuardLock|TestOnlyOneProgramHoldsTheServerLock|TestOnlyOneProgramHoldsTheDaemonLock|TestALockIsFreedWhenItsHolderCrashes|TestServerLockFileContents)$"

// The lock tests must notice a lock holder with each of these mistakes. They run in a
// separate `go test`, because a test cannot expect another test in its own run to fail.
func TestLockTestsCatchBrokenHolders(t *testing.T) {
	skipWithoutOwnBuild(t)
	if os.Getenv(candidateLockerEnv) != "" || os.Getenv(referenceLockerEnv) != "" {
		t.Skip("broken lock holders come from this checkout, so they are only compared with its own")
	}
	// Control run: with an unbroken holder the same command must pass, so a failure
	// below comes from the mistake and not from the setup.
	good := filepath.Join(t.TempDir(), exeName("good"))
	if err := buildLocker(good); err != nil {
		t.Fatal(err)
	}
	if out, err := lockTestRun(good); err != nil {
		t.Fatalf("the lock tests fail even with an unbroken holder: %v%s", err, out)
	}
	for _, b := range brokenLockers {
		t.Run(b.name, func(t *testing.T) {
			bad := buildBrokenWith(t, b, buildLocker)
			out, err := lockTestRun(bad)
			if err == nil {
				t.Fatalf("NOT CAUGHT: the lock tests passed with this mistake\n%s", out)
			}
			// Only a failed check in locks_test.go counts, not a failed build or setup.
			if !strings.Contains(string(out), "--- FAIL: Test") || !strings.Contains(firstFailure(string(out)), "locks_test.go:") {
				t.Fatalf("the lock tests did not run properly:\n%s", out)
			}
			t.Logf("caught: %s", firstFailure(string(out)))
		})
	}
}

// lockTestRun runs the lock tests in a separate `go test`, with candidate as the
// candidate holder.
func lockTestRun(candidate string) ([]byte, error) {
	cmd := exec.Command("go", "test", "-count=1", "-run", lockTests, ".")
	cmd.Env = append(os.Environ(), candidateLockerEnv+"="+candidate)
	return cmd.CombinedOutput()
}

func firstFailure(out string) string {
	for _, line := range strings.Split(out, "\n") {
		if strings.Contains(line, "_test.go:") {
			return strings.TrimSpace(line)
		}
	}
	return "(no message)"
}

// procTests are the tests that compare two process tools.
const procTests = "^(TestProgramSearchMatches|TestShimGuardMatches|TestStoppingEndsTheWholeTree)$"

// brokenProcTools each break one kind of process rule.
func brokenProcTools() []broken {
	list := []broken{
		{"a program in the current folder is accepted", "internal/runner/stream.go",
			"p, err := exec.LookPath(name)",
			"p, err := exec.LookPath(name); if errors.Is(err, exec.ErrDot) { err = nil }"},
		{"percent signs pass to a .cmd file", "internal/runner/stream.go", "<>^%", "<>^"},
	}
	if runtime.GOOS == "windows" {
		// On Windows, closing the job ends what is left in it, so a stop that is only
		// claimed can't be seen from outside. A job that lets processes leave it can.
		return append(list, broken{"grandchildren may leave the job", "internal/proctree/proctree_windows.go",
			"LimitFlags = windows.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE",
			"LimitFlags = windows.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | windows.JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK"})
	}
	return append(list, broken{"stopping is confirmed without checking", "internal/proctree/proctree.go",
		"gone, err := attempt()", "gone, err := true, error(nil)"})
}

func TestProcTestsCatchBrokenTools(t *testing.T) {
	skipWithoutOwnBuild(t)
	if os.Getenv(candidateProcsEnv) != "" || os.Getenv(referenceProcsEnv) != "" {
		t.Skip("broken process tools come from this checkout, so they are only compared with its own")
	}
	// Control run: with an unbroken tool the same command must pass, so a failure
	// below comes from the mistake and not from the setup.
	good := filepath.Join(t.TempDir(), exeName("good"))
	if err := buildProcTool(good); err != nil {
		t.Fatal(err)
	}
	if out, err := procTestRun(good); err != nil {
		t.Fatalf("the process tests fail even with an unbroken tool: %v%s", err, out)
	}
	for _, b := range brokenProcTools() {
		t.Run(b.name, func(t *testing.T) {
			bad := buildBrokenWith(t, b, buildProcTool)
			out, err := procTestRun(bad)
			if err == nil {
				t.Fatalf("NOT CAUGHT: the process tests passed with this mistake\n%s", out)
			}
			// Only a failed check in procs_test.go counts, not a failed build or setup.
			if !strings.Contains(string(out), "--- FAIL: Test") || !strings.Contains(firstFailure(string(out)), "procs_test.go:") {
				t.Fatalf("the process tests did not run properly:\n%s", out)
			}
			t.Logf("caught: %s", firstFailure(string(out)))
		})
	}
}

// procTestRun runs the process tests in a separate `go test`, with candidate as the
// candidate tool.
func procTestRun(candidate string) ([]byte, error) {
	cmd := exec.Command("go", "test", "-count=1", "-run", procTests, ".")
	cmd.Env = append(os.Environ(), candidateProcsEnv+"="+candidate)
	return cmd.CombinedOutput()
}
