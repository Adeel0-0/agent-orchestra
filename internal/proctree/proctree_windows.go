//go:build windows

package proctree

import (
	"fmt"
	"runtime"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"
)

// jobAccounting is JOBOBJECT_BASIC_ACCOUNTING_INFORMATION.
type jobAccounting struct {
	TotalUserTime             int64
	TotalKernelTime           int64
	ThisPeriodTotalUserTime   int64
	ThisPeriodTotalKernelTime int64
	TotalPageFaultCount       uint32
	TotalProcesses            uint32
	ActiveProcesses           uint32
	TotalTerminatedProcesses  uint32
}

// NewJob creates a Job Object that ends everything in it when its last handle is closed, also
// if this program is killed. The caller closes the handle.
func NewJob() (windows.Handle, error) {
	job, err := windows.CreateJobObject(nil, nil)
	if err != nil {
		return 0, fmt.Errorf("CreateJobObject: %w", err)
	}
	info := windows.JOBOBJECT_EXTENDED_LIMIT_INFORMATION{}
	info.BasicLimitInformation.LimitFlags = windows.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
	err = inPlace(&info, func(address uintptr) error {
		_, err := windows.SetInformationJobObject(job, windows.JobObjectExtendedLimitInformation,
			address, uint32(unsafe.Sizeof(info)))
		return err
	})
	if err != nil {
		windows.CloseHandle(job)
		return 0, fmt.Errorf("SetInformationJobObject: %w", err)
	}
	return job, nil
}

// inPlace calls f with the address of v as a number, and keeps v where it is meanwhile. Go moves
// a goroutine's stack when it grows, and doesn't correct addresses held as numbers: Windows would
// then read or overwrite memory that belongs to something else. x/sys/windows takes such numbers
// for job information.
func inPlace[T any](v *T, f func(address uintptr) error) error {
	var pinner runtime.Pinner
	pinner.Pin(v)
	defer pinner.Unpin()
	return f(uintptr(unsafe.Pointer(v)))
}

// KillJob terminates everything in job and waits until the job is empty. The caller
// keeps ownership of the handle.
func KillJob(job windows.Handle, timeout time.Duration) error {
	if job == 0 {
		return fmt.Errorf("%w: no Job Object", ErrUnconfirmed)
	}
	return killJob(timeout,
		func() error { return windows.TerminateJobObject(job, 1) },
		func() (uint32, error) { return activeProcesses(job) })
}

// killJob is KillJob with the system calls passed in, so tests can make them fail.
func killJob(timeout time.Duration, terminate func() error, countActive func() (uint32, error)) error {
	return confirm(timeout, func() (bool, error) {
		killErr := terminate()
		active, err := countActive()
		if err != nil {
			return false, fmt.Errorf("QueryInformationJobObject: %w", err)
		}
		if active == 0 {
			return true, nil
		}
		if killErr != nil {
			return false, fmt.Errorf("TerminateJobObject: %w", killErr)
		}
		return false, nil
	})
}

func activeProcesses(job windows.Handle) (uint32, error) {
	var info jobAccounting
	err := inPlace(&info, func(address uintptr) error {
		return windows.QueryInformationJobObject(job, windows.JobObjectBasicAccountingInformation,
			address, uint32(unsafe.Sizeof(info)), nil)
	})
	return info.ActiveProcesses, err
}
