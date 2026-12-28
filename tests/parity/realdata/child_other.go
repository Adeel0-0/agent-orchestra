//go:build !windows

package main

import "os/exec"

func tie(*exec.Cmd) (untie func(), err error) { return func() {}, nil }
