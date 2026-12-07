//go:build windows

package app

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/Adeel0-0/agent-orchestra/internal/runner"
)

// fakeShims puts git.cmd and gh.cmd on PATH (alone, so no real git is found). Each
// records that it ran and echoes its arguments; mk.cmd creates a marker, so an
// injected "&mk" in an argument would show up as injected.txt.
func fakeShims(t *testing.T) string {
	t.Helper()
	dir := t.TempDir()
	shim := "@type nul > \"%~dp0ran.txt\"\r\n@echo %*\r\n@exit /b 0\r\n"
	files := map[string]string{
		"git.cmd": shim,
		"gh.cmd":  shim,
		"mk.cmd":  "@type nul > \"%~dp0injected.txt\"\r\n",
	}
	for name, body := range files {
		if err := os.WriteFile(filepath.Join(dir, name), []byte(body), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	t.Setenv("PATH", dir)
	return dir
}

func assertNothingRan(t *testing.T, dir, what string, err error) {
	t.Helper()
	if err == nil || !strings.Contains(err.Error(), runner.ErrUnsafeShimArgument.Error()) {
		t.Errorf("%s: unsafe argument not refused: %v", what, err)
	}
	for _, marker := range []string{"ran.txt", "injected.txt"} {
		if _, statErr := os.Stat(filepath.Join(dir, marker)); statErr == nil {
			t.Errorf("%s: %s exists: a process started", what, marker)
			os.Remove(filepath.Join(dir, marker))
		}
	}
}

func TestGitRunRefusesUnsafeCommitMessageToGitShim(t *testing.T) {
	dir := fakeShims(t)
	for _, msg := range []string{"fix&mk", "100%PATH%", "line one\nline two", `say "hi"`} {
		_, err := gitRun(dir, gitWriteTimeout, "commit", "-q", "-m", msg)
		assertNothingRan(t, dir, "commit -m "+msg, err)
	}
}

func TestGitReadRefusesUnsafeArgumentToGitShim(t *testing.T) {
	dir := fakeShims(t)
	_, _, err := gitRead(dir, 1024, "diff", "x&mk")
	assertNothingRan(t, dir, "gitRead", err)
}

func TestRunGHRefusesUnsafePRTitleToGhShim(t *testing.T) {
	dir := fakeShims(t)
	_, err := runGH(dir, "pr", "create", "--title", "Fix&mk", "--body", "plain")
	assertNothingRan(t, dir, "gh pr create", err)
}

func TestGitShimInAFolderWithCmdMetacharactersIsRefused(t *testing.T) {
	dir := fakeShims(t)
	sub := filepath.Join(dir, "x&mk&y")
	if err := os.Mkdir(sub, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.Rename(filepath.Join(dir, "git.cmd"), filepath.Join(sub, "git.cmd")); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", sub+string(os.PathListSeparator)+dir)
	_, err := gitRun(dir, gitWriteTimeout, "status")
	if err == nil || !strings.Contains(err.Error(), runner.ErrUnsafeShimPath.Error()) {
		t.Errorf("not refused: %v", err)
	}
	if _, statErr := os.Stat(filepath.Join(dir, "injected.txt")); statErr == nil {
		t.Fatal("injected command ran")
	}
}

func TestGitAndGhShimsStillRunWithPlainArguments(t *testing.T) {
	dir := fakeShims(t)
	if out, err := gitRun(dir, gitWriteTimeout, "commit", "-q", "-m", "Plain message, no metacharacters"); err != nil ||
		!strings.Contains(out, "Plain message") {
		t.Fatalf("gitRun: %q, %v", out, err)
	}
	if out, _, err := gitRead(dir, 4096, "rev-parse", "--verify", "HEAD"); err != nil || out == nil || !strings.Contains(*out, "rev-parse") {
		t.Fatalf("gitRead: %v, %v", out, err)
	}
	if out, err := runGH(dir, "pr", "create", "--title", "Plain title", "--body", "plain body"); err != nil ||
		!strings.Contains(out, "Plain title") {
		t.Fatalf("runGH: %q, %v", out, err)
	}
	if _, err := os.Stat(filepath.Join(dir, "injected.txt")); err == nil {
		t.Fatal("a plain argument ran another command")
	}
}
