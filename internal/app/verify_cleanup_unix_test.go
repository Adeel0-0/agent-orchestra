//go:build !windows

package app

import (
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"testing"
)

// The whole path with the real runner (Windows ends leftovers when the Job Object
// closes, so this needs a POSIX shell): Verify's command leaves a process running in
// the background, and Verify must stop it before it unblocks the folder.
func TestVerifyStopsWhatItsCommandLeftRunning(t *testing.T) {
	f := newReviewFixture(t)
	writeFile(t, filepath.Join(f.project, "orchestra.json"),
		`{"pipeline": {"verify_command": "sleep 60 & echo $! > leftover.pid"}}`)
	s := f.isolated()
	f.verify(s.ID)
	if result := f.lastVerifyResult(s.ID); result == nil || result["ok"] != true {
		t.Fatalf("verify result %v", result)
	}
	if b := must[bool](t)(f.store.Blocked(s.ID)); b {
		t.Fatal("a clean Verify left the folder blocked")
	}
	raw := strings.TrimSpace(readFile(t, filepath.Join(*s.Worktree, "leftover.pid")))
	pid, err := strconv.Atoi(raw)
	if err != nil {
		t.Fatalf("pid file: %q", raw)
	}
	if syscall.Kill(pid, 0) == nil {
		syscall.Kill(pid, syscall.SIGKILL)
		t.Fatal("the process Verify's command left running survived Verify")
	}
}
