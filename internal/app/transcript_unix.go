//go:build !windows

package app

import (
	"errors"
	"os"
	"syscall"

	"golang.org/x/sys/unix"
)

// openAppendNoFollow opens path for appending, creating it if missing. It
// refuses a symlink at path (O_NOFOLLOW), anything that is not a regular file
// and a file with more than one hard link; O_NONBLOCK keeps a planted FIFO from
// blocking the open.
func openAppendNoFollow(path string) (*os.File, error) {
	f, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_APPEND|unix.O_NOFOLLOW|unix.O_NONBLOCK, 0o600)
	if err != nil {
		return nil, err
	}
	info, err := f.Stat()
	if err != nil {
		f.Close()
		return nil, err
	}
	st, ok := info.Sys().(*syscall.Stat_t)
	if !info.Mode().IsRegular() || !ok || st.Nlink > 1 {
		f.Close()
		return nil, errors.New("transcript mirror is not a regular file")
	}
	return f, nil
}
