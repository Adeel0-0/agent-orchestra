// Package proctree stops a process tree and confirms that it is gone. A kill request
// that succeeds is not proof: callers must treat ErrUnconfirmed as "something may
// still be running and writing files".
//
// It only sees processes that are still in the Job Object (Windows) or process group
// (elsewhere) they were started in. Children normally stay in both. But on Linux and
// macOS a child can move itself to another group or session, and on Windows a system
// service can start a process outside the job. Neither can be seen here.
package proctree

import (
	"errors"
	"fmt"
	"time"
)

const (
	// Timeout is how long callers normally wait for a tree to stop.
	Timeout = 10 * time.Second

	pollInterval = 10 * time.Millisecond
)

// ErrUnconfirmed means some of the processes may still be running.
var ErrUnconfirmed = errors.New("could not confirm that all started processes have stopped")

// confirm calls attempt until it reports that the tree is gone or timeout passes.
// Errors from attempt are retried, and the last one is included in the result.
func confirm(timeout time.Duration, attempt func() (gone bool, err error)) error {
	deadline := time.Now().Add(timeout)
	for {
		gone, err := attempt()
		if gone {
			return nil
		}
		if !time.Now().Before(deadline) {
			if err != nil {
				return fmt.Errorf("%w: %w", ErrUnconfirmed, err)
			}
			return fmt.Errorf("%w within %s", ErrUnconfirmed, timeout)
		}
		time.Sleep(pollInterval)
	}
}

// Reap runs wait (such as exec.Cmd.Wait) for at most timeout. Its result is ignored,
// because a non-zero exit still means that the process ended. After a timeout, wait
// keeps running in the background.
func Reap(wait func() error, timeout time.Duration) error {
	done := make(chan struct{})
	go func() {
		_ = wait()
		close(done)
	}()
	return WaitExit(done, timeout)
}

// WaitExit waits at most timeout for exited to be closed.
func WaitExit(exited <-chan struct{}, timeout time.Duration) error {
	timer := time.NewTimer(timeout)
	defer timer.Stop()
	select {
	case <-exited:
		return nil
	case <-timer.C:
		return fmt.Errorf("%w: the main process did not exit within %s", ErrUnconfirmed, timeout)
	}
}
