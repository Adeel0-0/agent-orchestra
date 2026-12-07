package app

import (
	"os/exec"
	"runtime"

	"github.com/Adeel0-0/agent-orchestra/internal/runner"
)

// shimGuard applies runner's cmd.exe argument guard to a command exec has resolved
// (cmd.Path), before it starts. On Windows a git.cmd or gh.cmd found on PATH runs
// through cmd.exe, so a commit message or PR title from the UI could otherwise run
// commands. A program exec could not find is left to fail when it starts.
func shimGuard(cmd *exec.Cmd) error {
	if runtime.GOOS != "windows" || cmd.Err != nil {
		return nil
	}
	return runner.CheckShimCommand(cmd)
}
