package bus

import (
	"errors"
	"os"
	"path/filepath"
	"testing"
)

func TestTryLockFileRefusesASecondHolderUntilTheFirstCloses(t *testing.T) {
	path := filepath.Join(t.TempDir(), "daemon.lock")
	open := func() *os.File {
		f, err := os.OpenFile(path, os.O_RDWR|os.O_CREATE, 0o644)
		if err != nil {
			t.Fatal(err)
		}
		return f
	}
	first, second := open(), open()
	defer second.Close()
	if err := TryLockFile(first); err != nil {
		t.Fatalf("first lock: %v", err)
	}
	if err := TryLockFile(second); !errors.Is(err, ErrFileLocked) {
		t.Fatalf("second lock = %v, want ErrFileLocked", err)
	}
	first.Close() // closing the holder frees the lock
	if err := TryLockFile(second); err != nil {
		t.Fatalf("lock after the holder closed: %v", err)
	}
}
