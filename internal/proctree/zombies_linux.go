//go:build linux

package proctree

import (
	"bytes"
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"strconv"
	"syscall"
)

// onlyZombies reports whether every visible member of the group has already died and
// is only waiting to be reaped. Without this, a container whose first process never
// reaps orphans would keep a dead group alive forever. Anything it cannot read or
// understand counts as "still running".
func onlyZombies(pgid int) bool {
	// A /proc mounted with hidepid hides other users' processes, so a live one (such as
	// a setuid child) could be missed. Process 1 belongs to root and is hidden then too.
	if _, err := os.ReadFile("/proc/1/stat"); err != nil {
		return false
	}
	entries, err := os.ReadDir("/proc")
	if err != nil {
		return false
	}
	found := false
	for _, entry := range entries {
		if _, err := strconv.Atoi(entry.Name()); err != nil {
			continue
		}
		data, err := os.ReadFile(filepath.Join("/proc", entry.Name(), "stat"))
		if err != nil {
			if processGone(err) {
				continue // it ended during the scan
			}
			return false
		}
		dead, group, ok := parseStat(data)
		if !ok {
			return false
		}
		if group != pgid {
			continue
		}
		if !dead {
			return false
		}
		found = true
	}
	return found
}

// Fields of /proc/<pid>/stat, counted from the state (proc(5) field 3).
const (
	statState   = 0
	statGroup   = 2
	statThreads = 17
)

// parseStat reads whether a process is dead, and its process group, from
// /proc/<pid>/stat. The command name is in parentheses and can contain spaces and
// parentheses itself, so the fields are read after the last one. A process whose main
// thread has ended shows as a zombie even while its other threads still run, so it is
// only dead when no other thread is left.
func parseStat(data []byte) (dead bool, pgid int, ok bool) {
	end := bytes.LastIndexByte(data, ')')
	if end < 0 {
		return false, 0, false
	}
	fields := bytes.Fields(data[end+1:])
	if len(fields) <= statThreads {
		return false, 0, false
	}
	pgid, err := strconv.Atoi(string(fields[statGroup]))
	if err != nil {
		return false, 0, false
	}
	threads, err := strconv.Atoi(string(fields[statThreads]))
	if err != nil {
		return false, 0, false
	}
	state := string(fields[statState])
	return (state == "Z" || state == "X") && threads <= 1, pgid, true
}

// processGone reports whether reading /proc/<pid>/stat failed because the process ended.
func processGone(err error) bool {
	return errors.Is(err, fs.ErrNotExist) || errors.Is(err, syscall.ESRCH)
}
