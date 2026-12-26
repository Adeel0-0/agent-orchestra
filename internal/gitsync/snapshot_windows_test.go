//go:build windows

package gitsync

import (
	"errors"
	"os"
	"path/filepath"
	"testing"
	"time"

	"golang.org/x/sys/windows"
)

// While git replaces the index, it holds the file with the right to delete it, and Windows
// refuses os.ReadFile, which doesn't share that right. The handoff must not be skipped for it.
func TestCopyWaitsForAnIndexThatGitIsReplacing(t *testing.T) {
	dir := t.TempDir()
	index, copied := filepath.Join(dir, "index"), filepath.Join(dir, "copy")
	if err := os.WriteFile(index, []byte("index"), 0o600); err != nil {
		t.Fatal(err)
	}
	name, err := windows.UTF16PtrFromString(index)
	if err != nil {
		t.Fatal(err)
	}
	replacing, err := windows.CreateFile(name, windows.DELETE,
		windows.FILE_SHARE_READ|windows.FILE_SHARE_WRITE|windows.FILE_SHARE_DELETE,
		nil, windows.OPEN_EXISTING, windows.FILE_ATTRIBUTE_NORMAL, 0)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.ReadFile(index); !errors.Is(err, windows.ERROR_SHARING_VIOLATION) {
		windows.CloseHandle(replacing)
		t.Fatalf("one try should be refused, got %v", err)
	}
	time.AfterFunc(75*time.Millisecond, func() { windows.CloseHandle(replacing) })
	if err := copyWithTime(index, copied); err != nil {
		t.Fatal(err)
	}
	if data, err := os.ReadFile(copied); err != nil || string(data) != "index" {
		t.Fatalf("copied %q, %v", data, err)
	}
}
