//go:build !windows

package runner

import (
	"context"
	"fmt"
	"os/exec"
	"syscall"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/proctree"
)

func buildCommand(ctx context.Context, c Command) (*exec.Cmd, error) {
	var cmd *exec.Cmd
	if c.Args != nil {
		if len(c.Args) == 0 {
			return nil, fmt.Errorf("empty command")
		}
		cmd = exec.CommandContext(ctx, c.Args[0], c.Args[1:]...)
	} else {
		cmd = exec.CommandContext(ctx, "/bin/sh", "-c", c.Shell)
	}
	// Own process group: the pgid is the child's pid, so kill(-pgid) ends the tree.
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	return cmd, nil
}

type processGroup struct{ pid int }

func newProcessGroup(*exec.Cmd) (*processGroup, error) { return &processGroup{}, nil }

// started records the process. A new process group never fails to form here (Setpgid
// is part of starting the process), so needJob changes nothing.
func (g *processGroup) started(pid int, _ bool) error {
	g.pid = pid
	return nil
}

func (g *processGroup) kill() error {
	if g.pid == 0 {
		return nil
	}
	err := syscall.Kill(-g.pid, syscall.SIGKILL)
	if err == syscall.ESRCH {
		return nil
	}
	return err
}

// confirmStopped ends everything in the group, including what the command left running
// after it exited (for example `npm run dev &`), and waits until the group is gone. The
// kernel does not reuse a pid while it is still the id of a live process group. Once the
// group is empty, its id could in theory be reused before this runs, but that would need
// the system's process ids to wrap around in that moment.
func (g *processGroup) confirmStopped(timeout time.Duration) error {
	return proctree.KillGroup(g.pid, timeout)
}

func (g *processGroup) close() {}
