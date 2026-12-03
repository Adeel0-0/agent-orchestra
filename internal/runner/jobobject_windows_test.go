//go:build windows

package runner

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"golang.org/x/sys/windows"

	"github.com/Adeel0-0/agent-orchestra/internal/proctree"
)

// refuseJobs makes every Job Object assignment fail, as on a computer where another
// job forbids it, until the test ends.
func refuseJobs(t *testing.T) {
	t.Helper()
	saved := assignToJob
	assignToJob = func(windows.Handle, windows.Handle) error { return windows.ERROR_ACCESS_DENIED }
	t.Cleanup(func() { assignToJob = saved })
}

// An agent that Windows won't put in a Job Object must never run: without the job,
// what it starts could not be stopped or checked later.
func TestStreamRefusesToStartWithoutAJobObject(t *testing.T) {
	refuseJobs(t)
	marker := filepath.Join(t.TempDir(), "ran")
	p, err := StartStream([]string{os.Args[0], "-test.run=NONE"}, StreamOptions{
		Env: map[string]string{helperEnv: "mark-now", "MARKER": marker},
	})
	if err == nil {
		p.Kill()
		t.Fatal("StartStream started an agent outside a Job Object")
	}
	if !errors.Is(err, ErrNoJobObject) {
		t.Fatalf("error %v does not wrap ErrNoJobObject", err)
	}
	if errors.Is(err, proctree.ErrUnconfirmed) {
		t.Fatalf("error %v says cleanup failed, but the agent never ran", err)
	}
	if !strings.Contains(err.Error(), "Job Object") {
		t.Fatalf("error %q does not say why", err)
	}
	time.Sleep(time.Second) // a resumed process would write its marker at once
	if _, statErr := os.Stat(marker); !errors.Is(statErr, os.ErrNotExist) {
		t.Fatalf("the agent ran (marker: %v)", statErr)
	}
}

// Commands run with Run are not refused: they still run, and their cleanup counts as
// failed, as before (an owner decision; only agents are refused).
func TestRunWithoutAJobObjectStillRunsButIsNeverClean(t *testing.T) {
	refuseJobs(t)
	marker := filepath.Join(t.TempDir(), "ran")
	res := New(t.TempDir()).Run(ArgsCommand(os.Args[0], "-test.run=NONE"),
		Options{Env: map[string]string{helperEnv: "mark-now", "MARKER": marker}})
	if res.Success || !errors.Is(res.Cleanup, proctree.ErrUnconfirmed) {
		t.Fatalf("success %v, cleanup %v", res.Success, res.Cleanup)
	}
	if _, err := os.Stat(marker); err != nil {
		t.Fatalf("the command did not run: %v", err)
	}
}
