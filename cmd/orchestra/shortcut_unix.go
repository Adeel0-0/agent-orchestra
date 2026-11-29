//go:build !windows

package main

import (
	"os"
	"path/filepath"
	"runtime"
)

// shortcutPath is ~/Applications/Agent Orchestra.command on macOS and the user's
// applications folder (XDG) elsewhere.
func shortcutPath() (string, error) {
	home, err := os.UserHomeDir()
	if err != nil {
		return "", err
	}
	if runtime.GOOS == "darwin" {
		return filepath.Join(home, "Applications", "Agent Orchestra.command"), nil
	}
	data := os.Getenv("XDG_DATA_HOME")
	if data == "" {
		data = filepath.Join(home, ".local", "share")
	}
	return filepath.Join(data, "applications", "agent-orchestra.desktop"), nil
}

func writeLauncher(path, exe string) error {
	if runtime.GOOS == "darwin" {
		return os.WriteFile(path, []byte(commandScript(exe)), 0o755)
	}
	return os.WriteFile(path, []byte(desktopEntry(exe)), 0o644)
}
