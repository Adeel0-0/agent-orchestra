//go:build windows

package proctree

import (
	"fmt"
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
	err := windows.QueryInformationJobObject(job, windows.JobObjectBasicAccountingInformation,
		uintptr(unsafe.Pointer(&info)), uint32(unsafe.Sizeof(info)), nil)
	return info.ActiveProcesses, err
}
