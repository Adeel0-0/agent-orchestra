//go:build linux

package proctree

import (
	"os/exec"
	"strings"
	"syscall"
	"testing"
	"time"
)

func TestParseStatHandlesOddCommandNames(t *testing.T) {
	// After the group (77): 14 other fields, then the thread count.
	stat := func(state, threads string) []byte {
		return []byte("42 (a) Z 1 (b) " + state + " 1 77" + strings.Repeat(" 0", 14) + " " + threads + " 0\n")
	}
	for _, c := range []struct {
		state, threads string
		dead           bool
	}{{"S", "1", false}, {"Z", "1", true}, {"X", "0", true}, {"Z", "2", false}, {"D", "1", false}} {
		dead, pgid, ok := parseStat(stat(c.state, c.threads))
		if !ok || dead != c.dead || pgid != 77 {
			t.Errorf("%+v: dead %v group %d ok %v", c, dead, pgid, ok)
		}
	}
	for _, bad := range []string{"", "42 no parentheses", "42 (x) S", "42 (x) S 1 notanumber", string(stat("Z", "many"))} {
		if _, _, ok := parseStat([]byte(bad)); ok {
			t.Errorf("accepted %q", bad)
		}
	}
}

func TestOnlyZombiesTellsDeadFromRunning(t *testing.T) {
	cmd := exec.Command("sleep", "60")
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	pid := cmd.Process.Pid
	defer cmd.Wait()
	defer cmd.Process.Kill()
	if onlyZombies(pid) {
		t.Fatal("a running process was reported as a zombie")
	}
	// Not reaped yet, so after SIGKILL it stays a zombie.
	if err := KillGroup(pid, 5*time.Second); err != nil {
		t.Fatalf("unreaped group: %v", err)
	}
	if !onlyZombies(pid) {
		t.Fatal("the dead process was not recognized as a zombie")
	}
}
