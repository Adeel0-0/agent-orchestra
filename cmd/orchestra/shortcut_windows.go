//go:build windows

package main

import (
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
)

// shortcutPath is the current user's Start menu entry.
func shortcutPath() (string, error) {
	appData := os.Getenv("APPDATA")
	if appData == "" {
		return "", errors.New("APPDATA is not set, so the Start menu folder is unknown")
	}
	return filepath.Join(appData, "Microsoft", "Windows", "Start Menu", "Programs", "Agent Orchestra.lnk"), nil
}

// shortcutScript creates a .lnk with the Windows Script Host. Paths arrive through
// environment variables, never inside the script text, so no path can change what runs.
const shortcutScript = `$ErrorActionPreference = 'Stop'
$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:ORCHESTRA_LNK)
$s.TargetPath = $env:ORCHESTRA_EXE
$s.Arguments = 'ui'
$s.WorkingDirectory = $env:USERPROFILE
$s.Description = 'Agent Orchestra workspace'
$s.Save()`

func writeLauncher(path, exe string) error {
	root := os.Getenv("SystemRoot")
	if root == "" {
		root = `C:\Windows`
	}
	ps := filepath.Join(root, "System32", "WindowsPowerShell", "v1.0", "powershell.exe")
	cmd := exec.Command(ps, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", shortcutScript)
	cmd.Env = append(os.Environ(), "ORCHESTRA_LNK="+path, "ORCHESTRA_EXE="+exe)
	if out, err := cmd.CombinedOutput(); err != nil {
		return fmt.Errorf("creating the shortcut failed: %v: %s", err, strings.TrimSpace(string(out)))
	}
	return nil
}
