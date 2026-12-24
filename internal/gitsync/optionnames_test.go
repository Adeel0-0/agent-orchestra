package gitsync

import (
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

// fakeGit puts a git on PATH that only appends its arguments to calls.txt, and returns
// a function that reads the recorded calls.
func fakeGit(t *testing.T) func() []string {
	t.Helper()
	dir := t.TempDir()
	log := filepath.Join(dir, "calls.txt")
	name, body := "git", "#!/bin/sh\necho \"$*\" >> \""+log+"\"\n"
	if runtime.GOOS == "windows" {
		name, body = "git.bat", "@echo %*>> \"%~dp0calls.txt\"\r\n@exit /b 0\r\n"
	}
	if err := os.WriteFile(filepath.Join(dir, name), []byte(body), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", dir)
	return func() []string {
		data, err := os.ReadFile(log)
		if os.IsNotExist(err) {
			return nil
		}
		if err != nil {
			t.Fatal(err)
		}
		return strings.Fields(strings.ReplaceAll(string(data), "\r", ""))
	}
}

func TestGitStepsRefuseNamesThatGitWouldReadAsOptions(t *testing.T) {
	calls := fakeGit(t)
	steps := map[string]func(e *Engine) bool{
		`Fetch("--upload-pack=...")`:      func(e *Engine) bool { return e.Fetch(Pin{Remote: "--upload-pack=mk"}) },
		`Fetch("-x")`:                     func(e *Engine) bool { return e.Fetch(Pin{Remote: "-x"}) },
		`RebaseCommit(upstream "-xmk")`:   func(e *Engine) bool { _, ok := e.RebaseCommit("c", "main", "-xmk"); return ok },
		`RebaseCommit(upstream "--exec")`: func(e *Engine) bool { _, ok := e.RebaseCommit("c", "main", "--exec=mk"); return ok },
		`FastForwardBranch(remote "-")`:   func(e *Engine) bool { return e.FastForwardBranch("dev", "main", Pin{Remote: "--receive-pack=mk"}) },
		`FastForwardBranch(source "-")`:   func(e *Engine) bool { return e.FastForwardBranch("dev", "--force", Pin{Remote: "origin"}) },
		`FastForwardBranch(target "-")`:   func(e *Engine) bool { return e.FastForwardBranch("-x", "main", Pin{Remote: "origin"}) },
		`FastForwardBranch(target "+")`:   func(e *Engine) bool { return e.FastForwardBranch("+main", "main", Pin{Remote: "origin"}) },
		`FastForwardBranch(target ":")`:   func(e *Engine) bool { return e.FastForwardBranch(":main", "main", Pin{Remote: "origin"}) },
		`FastForwardBranch(remote "")`:    func(e *Engine) bool { return e.FastForwardBranch("dev", "main", Pin{Remote: ""}) },
		`Fetch("")`:                       func(e *Engine) bool { return e.Fetch(Pin{Remote: ""}) },
		`RebaseCommit(branch "+x")`:       func(e *Engine) bool { _, ok := e.RebaseCommit("c", "+x", "origin/main"); return ok },
		`FastForwardBranch(source "+")`:   func(e *Engine) bool { return e.FastForwardBranch("dev", "+main", Pin{Remote: "origin"}) },
		`FastForwardBranch(source "")`:    func(e *Engine) bool { return e.FastForwardBranch("dev", "", Pin{Remote: "origin"}) },
		`FastForwardBranch(source ":")`:   func(e *Engine) bool { return e.FastForwardBranch("dev", ":x", Pin{Remote: "origin"}) },
	}
	for name, step := range steps {
		e := New(t.TempDir())
		if step(e) {
			t.Errorf("%s: accepted", name)
		}
		if !strings.HasPrefix(e.LastError, "refusing ") || !strings.Contains(e.LastError, " name ") {
			t.Errorf("%s: LastError %q does not explain the refusal", name, e.LastError)
		}
		if got := calls(); len(got) != 0 {
			t.Fatalf("%s: git ran: %q", name, got)
		}
	}
}

func TestNameErrorTexts(t *testing.T) {
	want := map[string]string{
		"-x":    `refusing branch name "-x": it starts with "-", so git would read it as an option`,
		"+main": `refusing branch name "+main": it starts with "+", so git would read it as a force-push refspec`,
		":main": `refusing branch name ":main": it starts with ":", so git would read it as a delete refspec`,
		"":      `refusing branch name "": it is empty`,
		"main":  "",
		"a-+:b": "",
	}
	for value, text := range want {
		if got := NameError("branch", value); got != text {
			t.Errorf("%q: got %q want %q", value, got, text)
		}
	}
}

func TestGitStepsStillRunWithNormalNames(t *testing.T) {
	calls := fakeGit(t)
	e := New(t.TempDir())
	if !e.Fetch(Pin{Remote: "origin"}) || !e.FastForwardBranch("dev", "main", Pin{Remote: "origin"}) ||
		!e.FastForwardBranch("feature/x-1", "0a1b2c", Pin{Remote: "my-remote"}) {
		t.Fatalf("a normal name was refused: %q", e.LastError)
	}
	want := "fetch origin --prune push origin main:refs/heads/dev push my-remote 0a1b2c:refs/heads/feature/x-1"
	if got := strings.Join(calls(), " "); got != want {
		t.Fatalf("git calls\n got %q\nwant %q", got, want)
	}
}
