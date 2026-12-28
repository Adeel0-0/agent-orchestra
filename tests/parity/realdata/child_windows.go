package main

import (
	"os/exec"

	"golang.org/x/sys/windows"

	"github.com/Adeel0-0/agent-orchestra/internal/proctree"
)

// tie makes Windows end the server when this tool ends in any way, so that none is left with
// the copy of the data.
func tie(cmd *exec.Cmd) (untie func(), err error) {
	job, err := proctree.NewJob()
	if err != nil {
		return nil, err
	}
	process, err := windows.OpenProcess(windows.PROCESS_SET_QUOTA|windows.PROCESS_TERMINATE, false, uint32(cmd.Process.Pid))
	if err == nil {
		err = windows.AssignProcessToJobObject(job, process)
		windows.CloseHandle(process)
	}
	if err != nil {
		windows.CloseHandle(job)
		return nil, err
	}
	return func() { windows.CloseHandle(job) }, nil
}
