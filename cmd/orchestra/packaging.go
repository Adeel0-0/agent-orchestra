package main

// Packaging conveniences: `orchestra version` and `orchestra shortcut`, which adds a
// launcher to the Start menu (Windows), the app menu (Linux) or ~/Applications (macOS)
// that opens the browser workspace, like starting a desktop app.

import (
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"runtime"
	"runtime/debug"
	"strings"
)

// version is set by release builds: -ldflags "-X main.version=v0.7.0".
var version = ""

func versionString() string {
	v := version
	if v == "" {
		if info, ok := debug.ReadBuildInfo(); ok && info.Main.Version != "" && info.Main.Version != "(devel)" {
			v = info.Main.Version // `go install ...@vX` records the module version
		} else {
			v = "dev"
		}
	}
	return fmt.Sprintf("orchestra %s (%s/%s)", v, runtime.GOOS, runtime.GOARCH)
}

func packagingCommands() []command {
	return []command{
		{name: "version", help: "Print the Orchestra version", usage: "version", stopAfter: -1, run: cmdVersion},
		{name: "shortcut", help: "Add (or --remove) a Start menu / app launcher entry that opens the workspace",
			usage: "shortcut [--remove]", stopAfter: -1, flags: []flagSpec{{Name: "remove", Kind: "bool"}}, run: cmdShortcut},
	}
}

func cmdVersion(p parsed, out, errOut io.Writer) int {
	fmt.Fprintln(out, versionString())
	return 0
}

func cmdShortcut(p parsed, out, errOut io.Writer) int {
	path, err := shortcutPath()
	if err != nil {
		fmt.Fprintf(errOut, "orchestra shortcut: %v\n", err)
		return 1
	}
	if p.bools["remove"] {
		if err := os.Remove(path); err != nil && !errors.Is(err, os.ErrNotExist) {
			fmt.Fprintf(errOut, "orchestra shortcut: %v\n", err)
			return 1
		}
		fmt.Fprintf(out, "Removed %s\n", path)
		return 0
	}
	exe, err := os.Executable()
	if err == nil {
		exe, err = filepath.EvalSymlinks(exe)
	}
	if err != nil {
		fmt.Fprintf(errOut, "orchestra shortcut: cannot find this program's path: %v\n", err)
		return 1
	}
	if temporaryBuild(exe) {
		fmt.Fprintf(errOut, "Warning: this orchestra was started with `go run` from a temporary folder (%s); "+
			"the shortcut will break when it is cleaned up. Install it first: go install ./cmd/orchestra\n", exe)
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		fmt.Fprintf(errOut, "orchestra shortcut: %v\n", err)
		return 1
	}
	if err := writeLauncher(path, exe); err != nil {
		fmt.Fprintf(errOut, "orchestra shortcut: %v\n", err)
		return 1
	}
	fmt.Fprintf(out, "Added %s\nIt opens the Orchestra workspace in your browser. Remove it with: orchestra shortcut --remove\n", path)
	return 0
}

func temporaryBuild(exe string) bool {
	dir := strings.ToLower(filepath.ToSlash(exe))
	return strings.Contains(dir, "/go-build")
}

// desktopEntry is a freedesktop.org launcher. The Exec argument is quoted per the
// Desktop Entry spec (backslash before " ` $ \), then string-escaped once more.
func desktopEntry(exe string) string {
	quoted := strings.NewReplacer(`\`, `\\`, `"`, `\"`, "`", "\\`", `$`, `\$`).Replace(exe)
	exec := strings.ReplaceAll(`"`+quoted+`" ui`, `\`, `\\`)
	return "[Desktop Entry]\nType=Application\nName=Agent Orchestra\n" +
		"Comment=Coding agents workspace\nExec=" + exec + "\nTerminal=true\nCategories=Development;\n"
}

// commandScript is a macOS .command file: double-clicking it opens Terminal and runs it.
func commandScript(exe string) string {
	return "#!/bin/sh\n# Agent Orchestra launcher (orchestra shortcut)\nexec '" +
		strings.ReplaceAll(exe, "'", `'\''`) + "' ui\n"
}
