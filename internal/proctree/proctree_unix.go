//go:build !windows

package proctree

import (
	"errors"
	"fmt"
	"syscall"
	"time"
)

// KillGroup sends SIGKILL to process group pgid and waits until the group is gone.
// The caller must reap the group's leader at the same time if it is a child, because
// an unreaped leader keeps the group alive.
func KillGroup(pgid int, timeout time.Duration) error {
	if pgid <= 1 {
		// kill(0) and kill(-1) would signal our own group or every process we can reach.
		return fmt.Errorf("%w: invalid process group %d", ErrUnconfirmed, pgid)
	}
	return killGroup(pgid, timeout,
		func() error { return syscall.Kill(-pgid, syscall.SIGKILL) },
		func() bool { return onlyZombies(pgid) })
}

// killGroup is KillGroup with the system calls passed in, so tests can make them fail.
func killGroup(pgid int, timeout time.Duration, kill func() error, allDead func() bool) error {
	return confirm(timeout, func() (bool, error) {
		// EPERM is not proof: macOS returns it for a group of zombies, and any system
		// can return it for a process we may not signal. Keep trying until ESRCH.
		err := kill()
		if errors.Is(err, syscall.ESRCH) {
			return true, nil
		}
		if err == nil && allDead() {
			return true, nil
		}
		if err != nil {
			return false, fmt.Errorf("kill process group %d: %w", pgid, err)
		}
		return false, nil
	})
}
