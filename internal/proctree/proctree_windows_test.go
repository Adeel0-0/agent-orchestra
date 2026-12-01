//go:build windows

package proctree

import (
	"errors"
	"os"
	"os/exec"
	"testing"
	"time"

	"golang.org/x/sys/windows"
)

func TestKillJobNeedsAUsableJob(t *testing.T) {
	if err := KillJob(0, time.Second); !errors.Is(err, ErrUnconfirmed) {
		t.Fatalf("no job: %v", err)
	}
	job, err := windows.CreateJobObject(nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := KillJob(job, time.Second); err != nil {
		t.Fatalf("empty job: %v", err)
	}
	windows.CloseHandle(job)
	if err := KillJob(job, 30*time.Millisecond); !errors.Is(err, ErrUnconfirmed) {
		t.Fatalf("closed job: %v", err)
	}
}

// A kill that "succeeds" is not proof: the job must really be empty.
func TestKillJobNeedsAnEmptyJobNotJustASuccessfulKill(t *testing.T) {
	kills := 0
	err := killJob(50*time.Millisecond,
		func() error { kills++; return nil },
		func() (uint32, error) { return 1, nil })
	if !errors.Is(err, ErrUnconfirmed) || kills < 2 {
		t.Fatalf("err = %v after %d kills", err, kills)
	}
}

const sleepEnv = "ORCHESTRA_PROCTREE_SLEEP"

func TestMain(m *testing.M) {
	if os.Getenv(sleepEnv) != "" {
		time.Sleep(60 * time.Second)
		os.Exit(0)
	}
	os.Exit(m.Run())
}

// Checks the real system call (and the layout of jobAccounting) on a live process.
func TestKillJobCountsAndStopsALiveProcess(t *testing.T) {
	job, err := windows.CreateJobObject(nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer windows.CloseHandle(job)
	cmd := exec.Command(os.Args[0], "-test.run=NONE")
	cmd.Env = append(os.Environ(), sleepEnv+"=1")
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer cmd.Wait()
	defer cmd.Process.Kill()
	h, err := windows.OpenProcess(windows.PROCESS_SET_QUOTA|windows.PROCESS_TERMINATE, false, uint32(cmd.Process.Pid))
	if err != nil {
		t.Fatal(err)
	}
	defer windows.CloseHandle(h)
	if err := windows.AssignProcessToJobObject(job, h); err != nil {
		t.Fatal(err)
	}
	if n, err := activeProcesses(job); err != nil || n != 1 {
		t.Fatalf("active = %d, %v; want 1", n, err)
	}
	if err := KillJob(job, Timeout); err != nil {
		t.Fatal(err)
	}
	if n, err := activeProcesses(job); err != nil || n != 0 {
		t.Fatalf("active = %d, %v; want 0", n, err)
	}
}
