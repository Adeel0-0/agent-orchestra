package runner

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/proctree"
)

// A command that exits normally can leave a background process behind (for example
// `npm run dev &` in a verify command). Run must not return while it still runs.
func TestRunEndsWhatTheCommandLeftRunning(t *testing.T) {
	marker := filepath.Join(t.TempDir(), "leftover_survived")
	res := New(t.TempDir()).Run(ArgsCommand(os.Args[0], "-test.run=NONE"),
		Options{Env: map[string]string{helperEnv: "spawn-exit", "MARKER": marker}})
	if !res.Success || res.Cleanup != nil {
		t.Fatalf("%+v", res)
	}
	time.Sleep(4 * time.Second) // the leftover writes the marker after 3 s
	if _, err := os.Stat(marker); err == nil {
		t.Fatal("a process the command left running survived Run")
	}
}

// unconfirmed really stops the tree, but reports that it could not confirm it.
func unconfirmed(g *processGroup, timeout time.Duration) error {
	return errors.Join(g.confirmStopped(timeout), proctree.ErrUnconfirmed)
}

func TestUnconfirmedCleanupIsNeverASuccess(t *testing.T) {
	cases := map[string]struct {
		cmd  Command
		opts Options
		env  string
	}{
		"exit 0":  {ArgsCommand(os.Args[0], "-test.run=NONE"), Options{}, "json"},
		"exit 3":  {ArgsCommand(os.Args[0], "-test.run=NONE"), Options{}, "exit3"},
		"timeout": {ArgsCommand(os.Args[0], "-test.run=NONE"), Options{Timeout: 200 * time.Millisecond}, "sleep"},
		"shell":   {ShellCommand("echo hello"), Options{}, ""},
	}
	for name, c := range cases {
		t.Run(name, func(t *testing.T) {
			r := New(t.TempDir())
			r.confirm = unconfirmed
			if c.env != "" {
				c.opts.Env = map[string]string{helperEnv: c.env}
			}
			res := r.Run(c.cmd, c.opts)
			if res.Success || !errors.Is(res.Cleanup, proctree.ErrUnconfirmed) {
				t.Fatalf("%+v", res)
			}
			if !strings.Contains(res.Stderr, "[cleanup]") {
				t.Fatalf("stderr does not say why: %q", res.Stderr)
			}
			if name == "exit 0" && (res.ExitCode != 0 || res.ParsedJSON == nil) {
				t.Fatalf("the real exit code and output were lost: %+v", res)
			}
		})
	}
	// Without a cleanup problem, nothing changes.
	res := New(t.TempDir()).Run(ArgsCommand(os.Args[0], "-test.run=NONE"), Options{Env: map[string]string{helperEnv: "json"}})
	if !res.Success || res.Cleanup != nil || strings.Contains(res.Stderr, "[cleanup]") {
		t.Fatalf("%+v", res)
	}
}

func TestWaitIsLimitedOnlyAfterTheCommandWasStopped(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	slow := func() error { time.Sleep(200 * time.Millisecond); return errors.New("exit status 1") }
	if err, ok := waitBounded(ctx, slow, time.Millisecond); !ok || err == nil || err.Error() != "exit status 1" {
		t.Fatalf("a running command was limited: %v %v", err, ok)
	}
	cancel()
	block := make(chan struct{})
	defer close(block)
	err, ok := waitBounded(ctx, func() error { <-block; return nil }, 30*time.Millisecond)
	if ok || !errors.Is(err, proctree.ErrUnconfirmed) {
		t.Fatalf("a command that never exits: %v %v", err, ok)
	}
}
