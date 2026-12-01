//go:build !windows

package proctree

import (
	"errors"
	"os/exec"
	"syscall"
	"testing"
	"time"
)

func TestKillGroupRefusesUnsafeGroups(t *testing.T) {
	for _, pgid := range []int{-5, 0, 1} {
		if err := KillGroup(pgid, time.Second); !errors.Is(err, ErrUnconfirmed) {
			t.Fatalf("group %d: %v", pgid, err)
		}
	}
}

func TestKillGroupConfirmsAStoppedGroup(t *testing.T) {
	cmd := exec.Command("/bin/sh", "-c", "sleep 60 & sleep 60")
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	go cmd.Wait() // reap the leader while the group is being stopped
	if err := KillGroup(cmd.Process.Pid, Timeout); err != nil {
		t.Fatal(err)
	}
}

// A signal that was sent, or refused, is not proof: the group must really be gone.
func TestKillGroupNeedsAGoneGroupNotJustASentSignal(t *testing.T) {
	cases := map[string]struct {
		kill    error
		allDead bool
		want    error
	}{
		"sent but still running":  {nil, false, ErrUnconfirmed},
		"not permitted":           {syscall.EPERM, false, ErrUnconfirmed},
		"not permitted, all dead": {syscall.EPERM, true, ErrUnconfirmed},
		"sent and all dead":       {nil, true, nil},
		"group is gone":           {syscall.ESRCH, false, nil},
	}
	for name, c := range cases {
		err := killGroup(1234, 50*time.Millisecond, func() error { return c.kill }, func() bool { return c.allDead })
		if !errors.Is(err, c.want) || (c.want == nil && err != nil) {
			t.Errorf("%s: err = %v, want %v", name, err, c.want)
		}
	}
}
