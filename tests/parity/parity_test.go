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
	"testing"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/bus"
)

// Set these to the full paths of two built programs to compare them. Without them, the
// suite builds this checkout's Go program and compares it with itself.
const (
	referenceEnv = "PARITY_REFERENCE"
	candidateEnv = "PARITY_CANDIDATE"
	// showTextEnv=1 adds the differing text to reports. Every scenario uses made-up data.
	showTextEnv = "PARITY_SHOW_TEXT"
)

var buildOnce struct {
	sync.Once
	dir, path string
	err       error
}

func TestMain(m *testing.M) {
	code := m.Run()
	for _, dir := range []string{buildOnce.dir, lockerOnce.dir, procToolOnce.dir, keyToolOnce.dir} {
		if dir != "" {
			os.RemoveAll(dir)
		}
	}
	os.Exit(code)
}

func exeName(name string) string {
	if runtime.GOOS == "windows" {
		return name + ".exe"
	}
	return name
}

func build(out string, extra ...string) error {
	args := append([]string{"build", "-p", "2", "-o", out}, extra...) // -p 2: leave room for other tests
	cmd := exec.Command("go", append(args, "./cmd/orchestra")...)
	cmd.Dir = filepath.Join("..", "..")
	if text, err := cmd.CombinedOutput(); err != nil {
		return fmt.Errorf("go build: %w\n%s", err, text)
	}
	return nil
}

func program(t *testing.T, env string) string {
	t.Helper()
	if path := os.Getenv(env); path != "" {
		if !filepath.IsAbs(path) {
			t.Fatalf("%s must be a full path, got %q", env, path)
		}
		return path
	}
	buildOnce.Do(func() {
		if buildOnce.dir, buildOnce.err = os.MkdirTemp("", "parity"); buildOnce.err == nil {
			buildOnce.path = filepath.Join(buildOnce.dir, exeName("orchestra"))
			buildOnce.err = build(buildOnce.path)
		}
	})
	if buildOnce.err != nil {
		t.Fatal(buildOnce.err)
	}
	return buildOnce.path
}

func mustRun(t *testing.T, s Scenario, pick Pick) []Result {
	t.Helper()
	results, err := Run(s, pick, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	return results
}

// The main check: the candidate alone, and both programs taking turns in one folder
// (each going first), must do exactly what the reference does alone.
func TestCandidateMatchesReference(t *testing.T) {
	ref, cand := program(t, referenceEnv), program(t, candidateEnv)
	var mu sync.Mutex
	var diffs []Difference
	t.Run("scenarios", func(t *testing.T) {
		for _, s := range Scenarios() {
			t.Run(s.Name, func(t *testing.T) {
				t.Parallel()
				want := mustRun(t, s, Always(ref))
				for mode, pick := range map[string]Pick{
					"candidate alone":           Always(cand),
					"reference, then candidate": Alternate(ref, cand),
					"candidate, then reference": Alternate(cand, ref),
				} {
					found := Compare(s.Name+" ("+mode+")", want, mustRun(t, s, pick))
					if len(found) > 0 {
						t.Errorf("%s: %d differences", mode, len(found))
					}
					mu.Lock()
					diffs = append(diffs, found...)
					mu.Unlock()
				}
			})
		}
	})
	if len(diffs) > 0 {
		t.Error(Report(diffs, os.Getenv(showTextEnv) == "1"))
	}
}

// Programs competing for the writer lock must have exactly one winner, and the lock
// and the log must agree on who it is.
func TestOnlyOneProgramWinsTheWriterLock(t *testing.T) {
	programs := []string{program(t, referenceEnv), program(t, candidateEnv)}
	for round := 0; round < 5; round++ {
		root := emptyWorkspace(t)
		outs := inParallel(t, 8, func(i int) (output, error) {
			return execute(programs[i%2], root, []string{"claim", fmt.Sprintf("T-%d", i), "--agent", fmt.Sprintf("agent-%d", i)})
		})
		winner := ""
		for i, out := range outs {
			switch out.exit {
			case 0:
				if winner != "" {
					t.Fatalf("round %d: %s and agent-%d both got the lock", round, winner, i)
				}
				winner = fmt.Sprintf("agent-%d", i)
			case 1:
			default:
				t.Fatalf("round %d: agent-%d exited with %d", round, i, out.exit)
			}
		}
		var lock map[string]any
		readJSON(t, filepath.Join(root, ".orchestra", "writer.lock"), &lock)
		if winner == "" || lock["agent_id"] != winner {
			t.Fatalf("round %d: winner %q, but the lock says %v", round, winner, lock["agent_id"])
		}
		if events := logLines(t, root); len(events) != 1 || events[0]["source_agent"] != winner {
			t.Fatalf("round %d: winner %s, log %v", round, winner, events)
		}
	}
}

// A program must wait while another one holds the operating system lock on
// writer.lock.guard. Unlike the race above, this does not depend on timing luck.
func TestProgramsWaitForTheGuardLock(t *testing.T) {
	for _, env := range []string{referenceEnv, candidateEnv} {
		if err := waitsForGuard(t, program(t, env)); err != nil {
			t.Errorf("%s: %v", env, err)
		}
	}
}

func waitsForGuard(t *testing.T, path string) error {
	t.Helper()
	root := emptyWorkspace(t)
	locks, err := bus.NewLockManager(filepath.Join(root, ".orchestra"))
	if err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	err = locks.WithGuard(func() error {
		go func() {
			out, err := execute(path, root, []string{"claim", "T-1"})
			if err == nil && out.exit != 0 {
				err = fmt.Errorf("claim exited with %d", out.exit)
			}
			done <- err
		}()
		select {
		case err := <-done:
			done <- err
			return errors.New("claim did not wait for the guard lock")
		case <-time.After(1500 * time.Millisecond):
			return nil
		}
	})
	// Always wait for the program, so it is not still using the folder afterwards.
	return errors.Join(err, <-done)
}

// Events written at the same time must all survive, each on its own line.
func TestParallelEventsAreNeverMixedUpOrLost(t *testing.T) {
	programs := []string{program(t, referenceEnv), program(t, candidateEnv)}
	root := emptyWorkspace(t)
	const n = 16
	payload := `{"text": "` + strings.Repeat("é", 400) + `"}`
	for i, out := range inParallel(t, n, func(i int) (output, error) {
		return execute(programs[i%2], root, []string{"emit", "TASK_PROGRESS", payload, "--agent", fmt.Sprintf("agent-%d", i)})
	}) {
		if out.exit != 0 {
			t.Fatalf("emit %d exited with %d", i, out.exit)
		}
	}
	ids, agents := map[any]bool{}, map[any]bool{}
	for _, event := range logLines(t, root) {
		ids[event["event_id"]], agents[event["source_agent"]] = true, true
	}
	if len(ids) != n || len(agents) != n {
		t.Fatalf("%d ids and %d agents in the log, want %d of each", len(ids), len(agents), n)
	}
}

func emptyWorkspace(t *testing.T) string {
	t.Helper()
	root, err := newWorkspace(Scenario{}, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	return root
}

func inParallel(t *testing.T, n int, f func(i int) (output, error)) []output {
	t.Helper()
	outs, errs := make([]output, n), make([]error, n)
	start := make(chan struct{})
	var wg sync.WaitGroup
	for i := 0; i < n; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			<-start
			outs[i], errs[i] = f(i)
		}(i)
	}
	close(start)
	wg.Wait()
	if err := errors.Join(errs...); err != nil {
		t.Fatal(err)
	}
	return outs
}

func readJSON(t *testing.T, path string, v any) {
	t.Helper()
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(data, v); err != nil {
		t.Fatalf("%s: %v", filepath.Base(path), err)
	}
}

func logLines(t *testing.T, root string) []map[string]any {
	t.Helper()
	data, err := os.ReadFile(filepath.Join(root, ".orchestra", "events.jsonl"))
	if err != nil {
		t.Fatal(err)
	}
	var events []map[string]any
	for i, line := range strings.Split(strings.TrimSuffix(string(data), "\n"), "\n") {
		var event map[string]any
		if err := json.Unmarshal([]byte(line), &event); err != nil {
			t.Fatalf("log line %d is damaged: %v", i+1, err)
		}
		events = append(events, event)
	}
	return events
}
