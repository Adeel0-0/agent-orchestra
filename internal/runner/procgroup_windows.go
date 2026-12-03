//go:build windows

package runner

import (
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"syscall"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"

	"github.com/Adeel0-0/agent-orchestra/internal/proctree"
)

// buildCommand runs shell strings exactly as Python's subprocess(shell=True)
// does on Windows: `<COMSPEC> /c "<command>"`, passed as the raw command line so
// Go's argument quoting (which cmd.exe does not understand) is not applied.
//
// Every process starts suspended; started() puts it in the Job Object and only then
// resumes it, so nothing it spawns can run outside the job.
func buildCommand(ctx context.Context, c Command) (*exec.Cmd, error) {
	attr := &syscall.SysProcAttr{CreationFlags: windows.CREATE_NEW_PROCESS_GROUP | windows.CREATE_SUSPENDED}
	if c.Args != nil {
		if len(c.Args) == 0 {
			return nil, fmt.Errorf("empty command")
		}
		cmd := exec.CommandContext(ctx, c.Args[0], c.Args[1:]...)
		cmd.SysProcAttr = attr
		return cmd, nil
	}
	comspec := os.Getenv("COMSPEC")
	if comspec == "" {
		comspec = "cmd.exe"
	}
	cmd := exec.CommandContext(ctx, comspec)
	attr.CmdLine = fmt.Sprintf(`%s /c "%s"`, comspec, c.Shell)
	cmd.SysProcAttr = attr
	return cmd, nil
}

// processGroup is a Job Object with KILL_ON_JOB_CLOSE. Children created after the
// process joins the job are in it too, so terminating the job ends the whole tree.
type processGroup struct {
	job      windows.Handle
	pid      int
	assigned bool
	closed   bool
}

func newProcessGroup(*exec.Cmd) (*processGroup, error) {
	job, err := windows.CreateJobObject(nil, nil)
	if err != nil {
		return nil, fmt.Errorf("CreateJobObject: %w", err)
	}
	info := windows.JOBOBJECT_EXTENDED_LIMIT_INFORMATION{}
	info.BasicLimitInformation.LimitFlags = windows.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
	if _, err := windows.SetInformationJobObject(job, windows.JobObjectExtendedLimitInformation,
		uintptr(unsafe.Pointer(&info)), uint32(unsafe.Sizeof(info))); err != nil {
		windows.CloseHandle(job)
		return nil, fmt.Errorf("SetInformationJobObject: %w", err)
	}
	return &processGroup{job: job}, nil
}

// assignToJob is windows.AssignProcessToJobObject. Tests replace it to act like a
// computer where another job forbids assignment. Tests that replace it must not call
// t.Parallel.
var assignToJob = windows.AssignProcessToJobObject

// started puts the suspended process in the job, then resumes it. If assignment
// fails (for example a parent job forbids it) and needJob is set, it returns
// ErrNoJobObject and leaves the process suspended, so it has run nothing: the caller
// must end it. Without needJob the process still runs and kill falls back to
// taskkill /T. If it cannot be resumed it is terminated.
func (g *processGroup) started(pid int, needJob bool) error {
	g.pid = pid
	var cause error
	if h, err := windows.OpenProcess(windows.PROCESS_SET_QUOTA|windows.PROCESS_TERMINATE, false, uint32(pid)); err == nil {
		cause = assignToJob(g.job, h)
		g.assigned = cause == nil
		windows.CloseHandle(h)
	} else {
		cause = fmt.Errorf("OpenProcess: %w", err)
	}
	if needJob && !g.assigned {
		return fmt.Errorf("%w (%v)", ErrNoJobObject, cause)
	}
	if err := resumeProcess(uint32(pid)); err != nil {
		g.kill()
		return err
	}
	return nil
}

// resumeProcess resumes the threads of a process created suspended (it has one).
func resumeProcess(pid uint32) error {
	snap, err := windows.CreateToolhelp32Snapshot(windows.TH32CS_SNAPTHREAD, 0)
	if err != nil {
		return fmt.Errorf("CreateToolhelp32Snapshot: %w", err)
	}
	defer windows.CloseHandle(snap)
	entry := windows.ThreadEntry32{Size: uint32(unsafe.Sizeof(windows.ThreadEntry32{}))}
	resumed := 0
	for err = windows.Thread32First(snap, &entry); err == nil; err = windows.Thread32Next(snap, &entry) {
		if entry.OwnerProcessID != pid {
			continue
		}
		thread, err := windows.OpenThread(windows.THREAD_SUSPEND_RESUME, false, entry.ThreadID)
		if err != nil {
			return fmt.Errorf("OpenThread: %w", err)
		}
		_, err = windows.ResumeThread(thread)
		windows.CloseHandle(thread)
		if err != nil {
			return fmt.Errorf("ResumeThread: %w", err)
		}
		resumed++
	}
	if resumed == 0 {
		return fmt.Errorf("could not find the command's main thread")
	}
	return nil
}

// kill ends the tree while the process may still be running. After close the pid
// may already belong to an unrelated process, so nothing is killed by pid then.
func (g *processGroup) kill() error {
	if g.closed {
		return nil
	}
	if g.assigned {
		if err := windows.TerminateJobObject(g.job, 1); err == nil {
			return nil
		}
	}
	if g.pid == 0 {
		return nil
	}
	taskkill := "taskkill.exe"
	if dir, err := windows.GetSystemDirectory(); err == nil {
		taskkill = filepath.Join(dir, "taskkill.exe") // never a taskkill.exe found on PATH
	}
	ctx, cancel := context.WithTimeout(context.Background(), proctree.Timeout)
	defer cancel()
	// The context kills a slow taskkill; the second limit is for one that cannot be killed.
	done := make(chan error, 1)
	go func() { done <- exec.CommandContext(ctx, taskkill, "/T", "/F", "/PID", strconv.Itoa(g.pid)).Run() }()
	select {
	case err := <-done:
		return err
	case <-time.After(proctree.Timeout + time.Second):
		return fmt.Errorf("%w: taskkill did not finish", proctree.ErrUnconfirmed)
	}
}

// confirmStopped ends everything left in the job and waits until it is empty. Without
// the job there is no reliable list of descendants (taskkill misses one whose parent
// has already exited), so that can never be confirmed.
func (g *processGroup) confirmStopped(timeout time.Duration) error {
	if !g.assigned {
		return fmt.Errorf("%w: Windows did not let Orchestra put the command in a Job Object (another job on this computer may prevent it), so the processes it started cannot be checked", proctree.ErrUnconfirmed)
	}
	return proctree.KillJob(g.job, timeout)
}

// close releases the job handle; KILL_ON_JOB_CLOSE ends anything still in it.
func (g *processGroup) close() {
	if g.job != 0 {
		windows.CloseHandle(g.job)
		g.job = 0
	}
	g.closed = true
}
