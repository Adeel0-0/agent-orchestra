package runner

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// shimDir makes a folder with tool.cmd and tool.bat, which record that they ran and
// echo their arguments, and mk.cmd, which creates a marker. An injected "&mk" in an
// argument to tool.cmd would run mk.cmd from the working folder.
func shimDir(t *testing.T) string {
	t.Helper()
	dir := t.TempDir()
	// On PATH, so an injected "mk" runs whatever cmd.exe's current-folder rules are.
	t.Setenv("PATH", dir+string(os.PathListSeparator)+os.Getenv("PATH"))
	tool := "@type nul > \"%~dp0ran.txt\"\r\n@echo %*\r\n@exit /b 0\r\n"
	files := map[string]string{
		"tool.cmd": tool,
		"tool.bat": tool,
		"mk.cmd":   "@type nul > \"%~dp0injected.txt\"\r\n",
	}
	for name, body := range files {
		if err := os.WriteFile(filepath.Join(dir, name), []byte(body), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	return dir
}

func requireWindows(t *testing.T) {
	t.Helper()
	if os.PathSeparator != '\\' {
		t.Skip("cmd.exe shims are Windows-only")
	}
}

func assertRefusedWithoutStarting(t *testing.T, dir, name string, res Result) {
	t.Helper()
	if res.Success || res.ExitCode != -1 {
		t.Errorf("%q: unsafe argument was not refused: exit %d, stdout %q", name, res.ExitCode, res.Stdout)
	}
	if !strings.Contains(res.Stderr, ErrUnsafeShimArgument.Error()) {
		t.Errorf("%q: stderr %q does not name the refusal", name, res.Stderr)
	}
	for _, marker := range []string{"ran.txt", "injected.txt"} {
		if _, err := os.Stat(filepath.Join(dir, marker)); err == nil {
			t.Errorf("%q: %s exists: a process started", name, marker)
			os.Remove(filepath.Join(dir, marker))
		}
	}
}

// Go test it matches: TestStreamGuardSeesCmdShimsWithTrailingSpacesOrDots (StartStream).
func TestRunRefusesCmdMetacharactersInShimArguments(t *testing.T) {
	requireWindows(t)
	dir := shimDir(t)
	t.Setenv("ORCH_GUARD_SECRET", "leaked-value")
	for _, arg := range []string{"x&mk", "%ORCH_GUARD_SECRET%", "a|mk", "a^b", "a\"b", "a!b", "a<b", "a>b"} {
		for _, shim := range []string{"tool.cmd", "TOOL.BAT"} {
			res := New(dir).Run(ArgsCommand(filepath.Join(dir, shim), arg), Options{})
			assertRefusedWithoutStarting(t, dir, shim+" "+arg, res)
			if strings.Contains(res.Stdout+res.Stderr, "leaked-value") {
				t.Errorf("%s %q: environment variable was expanded", shim, arg)
			}
		}
	}
}

func TestRunGuardSeesCmdShimsWithTrailingSpacesOrDots(t *testing.T) {
	requireWindows(t)
	dir := shimDir(t)
	names := []string{"tool.cmd ", "tool.cmd.", "TOOL.CMD . .", "tool.bat  ",
		"tool.cmd\\.", "tool.cmd\\.\\.", "tool.cmd/./.", "tool.cmd .\\."}
	for _, name := range names {
		// Joined by hand: filepath.Join would clean the name.
		res := New(dir).Run(ArgsCommand(dir+"\\"+name, "x&mk"), Options{})
		assertRefusedWithoutStarting(t, dir, name, res)
	}
}

func TestRunFindsShimOnPathAndRefusesUnsafeArgument(t *testing.T) {
	requireWindows(t)
	dir := shimDir(t)
	res := New(dir).Run(ArgsCommand("tool", "x&mk"), Options{})
	assertRefusedWithoutStarting(t, dir, "tool (PATH)", res)
	// PATHEXT decides which of tool.bat and tool.cmd is found.
	if !strings.Contains(res.Stderr, "to tool.bat:") && !strings.Contains(res.Stderr, "to tool.cmd:") {
		t.Errorf("refusal should name the opened file: %q", res.Stderr)
	}
}

func TestRunScriptRefusesUnsafeArgumentToBatchScript(t *testing.T) {
	requireWindows(t)
	dir := shimDir(t)
	res := New(dir).RunScript("tool.bat", []string{"x&mk"}, Options{})
	assertRefusedWithoutStarting(t, dir, "RunScript tool.bat", res)
}

func TestRunPassesPlainArgumentsToShims(t *testing.T) {
	requireWindows(t)
	dir := shimDir(t)
	for _, args := range [][]string{{"--version"}, {"auth", "status"}, {"hello", "a b", "x=y", "-c", "C:\\some\\path"}} {
		res := New(dir).Run(ArgsCommand(append([]string{filepath.Join(dir, "tool.cmd")}, args...)...), Options{})
		if !res.Success || !strings.Contains(res.Stdout, args[0]) {
			t.Errorf("%q: plain arguments refused or lost: %+v", args, res)
		}
	}
	if _, err := os.Stat(filepath.Join(dir, "injected.txt")); err == nil {
		t.Error("a plain argument ran another command")
	}
}

// The guard is only for cmd.exe: arguments to a real program may contain anything.
func TestRunPassesMetacharactersToNonShimPrograms(t *testing.T) {
	arg := `a&b|c%PATH%"d"^!`
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	res := New("").Run(ArgsCommand(exe, "-test.run=^$", arg), Options{})
	if !res.Success {
		t.Fatalf("metacharacters refused for a non-shim program: %+v", res)
	}
}

// A shim in a folder whose name cmd.exe would read as syntax: the path itself is on the
// command line cmd.exe parses, so "x&mk&y" would run mk.
func TestRunRefusesShimWhosePathHasCmdMetacharacters(t *testing.T) {
	requireWindows(t)
	dir := shimDir(t)
	sub := filepath.Join(dir, "x&mk&y")
	if err := os.Mkdir(sub, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(sub, "tool.cmd"), []byte("@exit /b 0\r\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	injected := filepath.Join(dir, "injected.txt")
	for _, args := range [][]string{{filepath.Join(sub, "tool.cmd")}, {filepath.Join(sub, "tool.cmd"), "plain"}} {
		res := New(dir).Run(ArgsCommand(args...), Options{})
		if res.Success || res.ExitCode != -1 || !strings.Contains(res.Stderr, ErrUnsafeShimPath.Error()) {
			t.Errorf("%q: not refused: %+v", args, res)
		}
		if _, err := os.Stat(injected); err == nil {
			t.Fatalf("%q: injected command ran", args)
		}
	}
	// Found through PATH too.
	os.Remove(filepath.Join(dir, "tool.cmd"))
	os.Remove(filepath.Join(dir, "tool.bat"))
	t.Setenv("PATH", sub+string(os.PathListSeparator)+os.Getenv("PATH"))
	res := New(dir).Run(ArgsCommand("tool"), Options{})
	if !strings.Contains(res.Stderr, ErrUnsafeShimPath.Error()) {
		t.Errorf("tool on PATH: not refused: %+v", res)
	}
	if _, err := os.Stat(injected); err == nil {
		t.Fatal("tool on PATH: injected command ran")
	}
	if _, err := StartStream([]string{filepath.Join(sub, "tool.cmd")}, StreamOptions{}); !errors.Is(err, ErrUnsafeShimPath) {
		t.Errorf("StartStream: not refused: %v", err)
	}
	if _, err := os.Stat(injected); err == nil {
		t.Fatal("StartStream: injected command ran")
	}
}
