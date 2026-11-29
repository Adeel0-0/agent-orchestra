package main

import (
	"bytes"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

func TestVersionCommand(t *testing.T) {
	var out, errOut bytes.Buffer
	if code := run([]string{"version"}, &out, &errOut); code != 0 {
		t.Fatalf("exit %d: %s", code, errOut.String())
	}
	want := runtime.GOOS + "/" + runtime.GOARCH
	if !strings.HasPrefix(out.String(), "orchestra ") || !strings.Contains(out.String(), want) {
		t.Fatalf("version output %q", out.String())
	}
	out.Reset()
	if code := run([]string{"--version"}, &out, &errOut); code != 0 || !strings.HasPrefix(out.String(), "orchestra ") {
		t.Fatalf("--version: %d %q", code, out.String())
	}
}

func TestLauncherFilesQuoteTheExecutablePath(t *testing.T) {
	exe := `/home/ada/my "tools"/orchestra $HOME`
	desktop := desktopEntry(exe)
	for _, want := range []string{"[Desktop Entry]", "Name=Agent Orchestra", "Terminal=true",
		// Desktop Entry spec: quote the argument (\" \$), then escape backslashes again.
		`Exec="/home/ada/my \\"tools\\"/orchestra \\$HOME" ui`} {
		if !strings.Contains(desktop, want) {
			t.Errorf("desktop entry lacks %q:\n%s", want, desktop)
		}
	}
	script := commandScript(`/Users/ada/it's here/orchestra`)
	if !strings.HasPrefix(script, "#!/bin/sh\n") || !strings.Contains(script, `exec '/Users/ada/it'\''s here/orchestra' ui`) {
		t.Errorf("command script:\n%s", script)
	}
}

func TestShortcutCreatesAndRemovesTheLauncher(t *testing.T) {
	home := t.TempDir()
	t.Setenv("APPDATA", filepath.Join(home, "AppData", "Roaming")) // Windows Start menu lives under it
	t.Setenv("HOME", home)
	t.Setenv("USERPROFILE", home)
	t.Setenv("XDG_DATA_HOME", filepath.Join(home, ".local", "share"))
	path, err := shortcutPath()
	if err != nil {
		t.Fatal(err)
	}
	if !strings.HasPrefix(path, home) {
		t.Fatalf("shortcut %s is outside the test home %s", path, home)
	}
	var out, errOut bytes.Buffer
	if code := run([]string{"shortcut"}, &out, &errOut); code != 0 {
		t.Fatalf("exit %d: %s", code, errOut.String())
	}
	if info, err := os.Stat(path); err != nil || info.Size() == 0 {
		t.Fatalf("launcher not created at %s: %v", path, err)
	}
	if !strings.Contains(out.String(), path) {
		t.Fatalf("output does not name the launcher: %q", out.String())
	}
	if code := run([]string{"shortcut", "--remove"}, &out, &errOut); code != 0 {
		t.Fatalf("remove exit %d: %s", code, errOut.String())
	}
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatalf("launcher still present: %v", err)
	}
	// Removing again is not an error.
	if code := run([]string{"shortcut", "--remove"}, &out, &errOut); code != 0 {
		t.Fatalf("second remove exit %d: %s", code, errOut.String())
	}
}
