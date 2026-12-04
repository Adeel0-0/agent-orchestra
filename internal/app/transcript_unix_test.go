//go:build !windows

package app

import (
	"os"
	"testing"
	"time"

	"golang.org/x/sys/unix"
)

// A FIFO planted at the mirror path must not block Append (O_NONBLOCK) and is
// not written to.
func TestStoreAppendDoesNotBlockOnPlantedTranscriptFIFO(t *testing.T) {
	f := newStoreFixture(t)
	sid := f.session().ID
	path := f.store.TranscriptPath(sid)
	os.Remove(path)
	if err := unix.Mkfifo(path, 0o600); err != nil {
		t.Skipf("mkfifo: %v", err)
	}
	done := make(chan error, 1)
	go func() {
		_, err := f.store.Append(sid, map[string]any{"type": "text.delta", "text": "x"}, nil)
		done <- err
	}()
	select {
	case err := <-done:
		if err != nil {
			t.Fatalf("journal write failed: %v", err)
		}
	case <-time.After(10 * time.Second):
		t.Fatal("Append blocked on a FIFO at the transcript path")
	}
}
