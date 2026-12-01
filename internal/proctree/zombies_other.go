//go:build !windows && !linux

package proctree

// onlyZombies cannot be checked here, so only an empty group counts as stopped.
func onlyZombies(int) bool { return false }
