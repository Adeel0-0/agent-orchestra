//go:build linux

package openrouter

import "golang.org/x/sys/unix"

const (
	ioctlGetTermios = unix.TCGETS
	ioctlSetTermios = unix.TCSETSF // also drops what was typed and not read
)
