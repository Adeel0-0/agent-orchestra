//go:build windows

package proctree

import (
	"errors"
	"fmt"
	"os"
	"os/exec"
	"testing"
	"time"
	"unsafe"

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

// atEveryDepth runs f on goroutines whose stacks are filled to different depths. A goroutine
// starts with a small stack, and Go moves it when it is full: at some depth that happens in the
// middle of what f calls.
func atEveryDepth(t *testing.T, f func() error) {
	t.Helper()
	const depths = 400
	wrong := 0
	for depth := 0; depth < depths; depth++ {
		result := make(chan error)
		go func(depth int) { result <- atDepth(depth, f) }(depth)
		if err := <-result; err != nil {
			wrong++
			t.Logf("depth %d: %v", depth, err)
		}
	}
	if wrong > 0 {
		t.Errorf("wrong at %d of %d stack depths", wrong, depths)
	}
}

//go:noinline
func atDepth(depth int, f func() error) error {
	if depth == 0 {
		return f()
	}
	err := atDepth(depth-1, f)
	if err != nil {
		return err // not a tail call: every level keeps its frame
	}
	return nil
}

// Windows gets the address of the variable that it writes its answer to. If Go moves the
// variable meanwhile, the answer is lost ("nothing runs any more") and overwrites other memory.
func TestTheCountOfProcessesIsRightAtEveryStackDepth(t *testing.T) {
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
	atEveryDepth(t, func() error {
		if n, err := activeProcesses(job); err != nil || n != 1 {
			return fmt.Errorf("active = %d, %v; want 1", n, err)
		}
		return nil
	})
}

// Without this limit, agents would outlive an `orchestra` that is killed.
func TestANewJobEndsItsProcessesAtEveryStackDepth(t *testing.T) {
	atEveryDepth(t, func() error {
		job, err := NewJob()
		if err != nil {
			return err
		}
		defer windows.CloseHandle(job)
		var info windows.JOBOBJECT_EXTENDED_LIMIT_INFORMATION
		err = inPlace(&info, func(address uintptr) error {
			return windows.QueryInformationJobObject(job, windows.JobObjectExtendedLimitInformation,
				address, uint32(unsafe.Sizeof(info)), nil)
		})
		if flags := info.BasicLimitInformation.LimitFlags; err != nil || flags != windows.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE {
			return fmt.Errorf("limits %#x, %v", flags, err)
		}
		return nil
	})
}
