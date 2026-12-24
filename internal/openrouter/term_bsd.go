//go:build darwin || freebsd || openbsd || netbsd || dragonfly

package openrouter

import "golang.org/x/sys/unix"

const (
	ioctlGetTermios = unix.TIOCGETA
	ioctlSetTermios = unix.TIOCSETAF // also drops what was typed and not read
)
