//go:build !windows

package tools

import (
	"os/exec"
	"syscall"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/proctree"
)

func shellCommand(command string) *exec.Cmd {
	return exec.Command("/bin/sh", "-c", command)
}

// procTree is the command's own session (and process group).
type procTree struct{ pid int }

func startTree(cmd *exec.Cmd) (*procTree, error) {
	cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true}
	if err := cmd.Start(); err != nil {
		return nil, err
	}
	return &procTree{pid: cmd.Process.Pid}, nil
}

// stop ends everything in the process group and confirms that it is gone.
func (t *procTree) stop(timeout time.Duration) error { return proctree.KillGroup(t.pid, timeout) }

func (t *procTree) close() {}
