package parity

import (
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

// These tests run the real `shortcut` command of both programs. The home folder, the Start
// menu folder (APPDATA) and the XDG folder it could use are all below the test's own.

// copied puts a program into folder, as a user would.
func copied(t *testing.T, program, folder string) string {
	t.Helper()
	if err := os.MkdirAll(folder, 0o755); err != nil {
		t.Fatal(err)
	}
	from, err := os.Open(program)
	if err != nil {
		t.Fatal(err)
	}
	defer from.Close()
	name := "orchestra"
	if runtime.GOOS == "windows" {
		name += ".exe"
	}
	path := filepath.Join(folder, name)
	to, err := os.OpenFile(path, os.O_CREATE|os.O_WRONLY, 0o755)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := io.Copy(to, from); err != nil {
		t.Fatal(err)
	}
	if err := to.Close(); err != nil {
		t.Fatal(err)
	}
	return path
}

// launcherText is what the launcher at path holds. Windows is asked for what a .lnk means.
func launcherText(t *testing.T, path string) string {
	t.Helper()
	info, err := os.Lstat(path)
	if err != nil {
		return "no launcher"
	}
	if info.IsDir() {
		return "a folder"
	}
	if runtime.GOOS != "windows" {
		data, err := os.ReadFile(path)
		if err != nil {
			t.Fatal(err)
		}
		return fmt.Sprintf("%s\n%s", info.Mode(), data)
	}
	cmd := exec.Command("powershell", "-NoProfile", "-NonInteractive", "-Command",
		`$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:LNK); $s.TargetPath, $s.Arguments, $s.WorkingDirectory, $s.Description, $s.IconLocation -join '|'`)
	cmd.Env = append(os.Environ(), "LNK="+path)
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("reading the shortcut: %v: %s", err, out)
	}
	return string(out)
}

func TestShortcutMatches(t *testing.T) {
	ref, cand := program(t, referenceEnv), program(t, candidateEnv)
	unix, windows := runtime.GOOS != "windows", runtime.GOOS == "windows"
	add, remove := []string{"shortcut"}, []string{"shortcut", "--remove"}
	// launcher is where it goes, below the test's folder.
	launcher := filepath.Join("data", "applications", "agent-orchestra.desktop")
	switch runtime.GOOS {
	case "windows":
		launcher = filepath.Join("appdata", "Microsoft", "Windows", "Start Menu", "Programs", "Agent Orchestra.lnk")
	case "darwin":
		launcher = filepath.Join("home", "Applications", "Agent Orchestra.command")
	}
	write := func(t *testing.T, path string) {
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(strings.Repeat("longer than a launcher\n", 100)), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	for name, c := range map[string]struct {
		skip     bool
		folder   string // where the program is
		env      []string
		prepare  func(t *testing.T, base string)
		steps    [][]string
		want     string
		launcher string // where it goes, if not in the usual place
	}{
		"add and remove":     {folder: "bin", steps: [][]string{add, add, remove, remove}, want: "Added "},
		"a name with quotes": {skip: windows, folder: `my "tools" $HOME \x\ it's` + " `a` é", steps: [][]string{add}, want: "Added "},
		"a name with spaces": {folder: "my tools & $env é", steps: [][]string{add}, want: "Added "},
		"go run":             {folder: "Go-Build123", steps: [][]string{add, remove}, want: "Warning: "},
		"an old launcher": {folder: "bin", prepare: func(t *testing.T, base string) { write(t, filepath.Join(base, launcher)) },
			steps: [][]string{add}, want: "Added "},
		"a file is in the way": {folder: "bin", prepare: func(t *testing.T, base string) { write(t, filepath.Dir(filepath.Join(base, launcher))) },
			steps: [][]string{add}, want: "exit status 1"},
		"a folder is in the way": {skip: windows, folder: "bin", prepare: func(t *testing.T, base string) {
			write(t, filepath.Join(base, launcher, "file"))
		}, steps: [][]string{add, remove}, want: "exit status 1"},
		"no folder known": {folder: "bin", env: []string{"HOME=", "XDG_DATA_HOME=", "APPDATA="}, steps: [][]string{add, remove}, want: "exit status 1"},
		"no XDG folder":   {skip: runtime.GOOS != "linux", folder: "bin", env: []string{"XDG_DATA_HOME="}, steps: [][]string{add, remove}, want: "/home/.local/share/applications/", launcher: filepath.Join("home", ".local", "share", "applications", "agent-orchestra.desktop")},
	} {
		t.Run(name, func(t *testing.T) {
			if c.skip {
				t.Skip("not on " + runtime.GOOS)
			}
			launcher := launcher
			if c.launcher != "" {
				launcher = c.launcher
			}
			shows := func(program string) string {
				root := emptyWorkspace(t)
				base := filepath.Dir(root)
				exe := copied(t, program, filepath.Join(base, c.folder))
				if c.prepare != nil {
					c.prepare(t, base)
				}
				env := append(append(environment(root), "APPDATA="+filepath.Join(base, "appdata"), "XDG_DATA_HOME="+filepath.Join(base, "data")), c.env...)
				var got []string
				for _, step := range c.steps {
					got = append(got, runCommand(t, exe, root, env, step...), launcherText(t, filepath.Join(base, launcher)))
				}
				text := strings.Join(got, "\n")
				for _, form := range rootForms(base) {
					text = strings.ReplaceAll(text, form, "<base>")
				}
				return text
			}
			want, got := shows(ref), shows(cand)
			if !strings.Contains(want, c.want) {
				t.Fatalf("the reference's result has no %q:\n%s", c.want, want)
			}
			if got != want {
				t.Errorf("%s\nreference:\n%s", got, want)
			}
		})
	}
	if unix {
		t.Run("started through a link", func(t *testing.T) {
			shows := func(program string) string {
				root := emptyWorkspace(t)
				base := filepath.Dir(root)
				link := filepath.Join(base, "link")
				if err := os.Symlink(copied(t, program, filepath.Join(base, "bin")), link); err != nil {
					t.Fatal(err)
				}
				env := append(environment(root), "XDG_DATA_HOME="+filepath.Join(base, "data"))
				text := runCommand(t, link, root, env, "shortcut") + launcherText(t, filepath.Join(base, launcher))
				for _, form := range rootForms(base) {
					text = strings.ReplaceAll(text, form, "<base>")
				}
				return text
			}
			if want, got := shows(ref), shows(cand); got != want || !strings.Contains(want, "/bin/orchestra") {
				t.Errorf("%s\nreference:\n%s", got, want)
			}
		})
	}
}
