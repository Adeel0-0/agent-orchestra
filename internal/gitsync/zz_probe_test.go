package gitsync

import (
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"
)

// Temporary: does a snapshot fail while another git refreshes the index?
func TestZZProbeSnapshotDuringStatus(t *testing.T) {
	if os.Getenv("ORCHESTRA_PROBE") == "" {
		t.Skip("probe")
	}
	repo := t.TempDir()
	git := func(args ...string) {
		if out, err := exec.Command("git", append([]string{"-C", repo}, args...)...).CombinedOutput(); err != nil {
			t.Fatalf("%v: %s", args, out)
		}
	}
	git("init", "-q")
	git("config", "user.email", "test@example.com")
	git("config", "user.name", "test")
	file := filepath.Join(repo, "a.txt")
	os.WriteFile(file, []byte("a"), 0o644)
	git("add", ".")
	git("commit", "-q", "-m", "init")
	stop := make(chan struct{})
	for i := 0; i < 2; i++ {
		go func() {
			for n := 0; ; n++ {
				select {
				case <-stop:
					return
				default:
				}
				at := time.Now().Add(time.Duration(n) * time.Second)
				os.Chtimes(file, at, at) // so that status has something to refresh
				exec.Command("git", "-C", repo, "status", "--porcelain=v1").Run()
			}
		}()
	}
	e := New(repo)
	reads, readErrs, snaps := 0, map[string]int{}, 0
	snapErrs := map[string]int{}
	index := filepath.Join(repo, ".git", "index")
	to := filepath.Join(t.TempDir(), "copy")
	for end := time.Now().Add(30 * time.Second); time.Now().Before(end); reads++ {
		if err := copyWithTime(index, to); err != nil {
			readErrs[err.Error()]++
		}
	}
	for end := time.Now().Add(60 * time.Second); time.Now().Before(end); snaps++ {
		if _, ok := e.Snapshot(); !ok {
			snapErrs[e.LastError]++
		}
	}
	close(stop)
	t.Logf("PROBE copies %d, failed %v", reads, readErrs)
	t.Logf("PROBE snapshots %d, failed %v", snaps, snapErrs)
}
