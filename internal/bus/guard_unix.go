//go:build !windows

package bus

import (
	"fmt"
	"os"

	"golang.org/x/sys/unix"
)

// lockGuardFile takes a blocking exclusive flock on f, like Python's
// fcntl.flock(fd, LOCK_EX). The kernel drops it if the holder dies.
func lockGuardFile(f *os.File) (func() error, error) {
	for {
		err := unix.Flock(int(f.Fd()), unix.LOCK_EX)
		if err == unix.EINTR {
			continue
		}
		if err != nil {
			return nil, fmt.Errorf("locking %s: %w", f.Name(), err)
		}
		return func() error { return unix.Flock(int(f.Fd()), unix.LOCK_UN) }, nil
	}
}

// TryLockFile takes a non-blocking exclusive flock on f, held until it is
// unlocked or f is closed. It returns ErrFileLocked if another open file holds
// it. The kernel drops the lock if the holder dies.
func TryLockFile(f *os.File) error {
	for {
		err := unix.Flock(int(f.Fd()), unix.LOCK_EX|unix.LOCK_NB)
		switch {
		case err == nil:
			return nil
		case err == unix.EINTR:
			continue
		case err == unix.EWOULDBLOCK:
			return ErrFileLocked
		default:
			return fmt.Errorf("locking %s: %w", f.Name(), err)
		}
	}
}

func isSharingViolation(error) bool { return false }
