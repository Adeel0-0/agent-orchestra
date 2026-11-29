//go:build windows

package app

import (
	"os"
	"path/filepath"
	"testing"

	"golang.org/x/sys/windows"
)

// GitHub's Windows runners (and some user profiles) have 8.3 short names in the temp
// path (C:\Users\RUNNER~1\...), while git records the long form in worktree links.
func TestSamePathTreatsShortAndLongWindowsNamesAsOne(t *testing.T) {
	long := filepath.Join(t.TempDir(), "A folder with a long name")
	if err := os.Mkdir(long, 0o755); err != nil {
		t.Fatal(err)
	}
	from, _ := windows.UTF16PtrFromString(long)
	buf := make([]uint16, 1024)
	n, err := windows.GetShortPathName(from, &buf[0], uint32(len(buf)))
	if err != nil || n == 0 {
		t.Skip("8.3 short names are disabled on this volume")
	}
	short := windows.UTF16ToString(buf[:n])
	if short == long {
		t.Skip("no distinct short name on this volume")
	}
	if !samePath(short, long) {
		t.Fatalf("%s and %s are the same folder", short, long)
	}
	if samePath(long, filepath.Dir(long)) {
		t.Fatal("different folders reported as the same")
	}
}
