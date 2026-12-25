//go:build !windows

package interrupt

import (
	"os"
	"os/signal"
	"syscall"
)

// ending are the signals besides Ctrl+C that end a program.
var ending = []os.Signal{syscall.SIGTERM, syscall.SIGHUP, syscall.SIGQUIT}

// KeepWriting makes a write to a closed stdout or stderr fail (EPIPE) instead of ending the
// program. The signal isn't ignored, because programs started later would inherit that; it is
// caught, and nobody looks at it: broken pipes to agents give it too.
func KeepWriting() { signal.Notify(make(chan os.Signal, 1), syscall.SIGPIPE) }

// ExitCode is what a shell shows for a program that sig ended.
func ExitCode(sig os.Signal) int {
	if number, ok := sig.(syscall.Signal); ok {
		return 128 + int(number)
	}
	return 1
}
