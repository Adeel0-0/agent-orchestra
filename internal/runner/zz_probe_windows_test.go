//go:build windows

package runner

import (
	"os"
	"os/exec"
	"runtime"
	"strings"
	"testing"
	"time"

	"golang.org/x/sys/windows"

	"github.com/Adeel0-0/agent-orchestra/internal/proctree"
)

var zzSink []byte

// Temporary: which part damages the memory of Go's runtime?
func TestZZProbe(t *testing.T) {
	kind := os.Getenv("ORCHESTRA_PROBE")
	if kind == "" {
		t.Skip("probe")
	}
	stop := make(chan struct{})
	for i := 0; i < 2; i++ {
		go func() {
			for {
				select {
				case <-stop:
					return
				default:
				}
				for j := 0; j < 200; j++ {
					zzSink = make([]byte, 2048)
				}
				runtime.GC()
			}
		}()
	}
	n := 0
	for end := time.Now().Add(20 * time.Second); time.Now().Before(end); n++ {
		done := make(chan error, 1)
		go func() { // a new, small stack each time, as in a test
			switch kind {
			case "walk":
				if err := resumeProcess(0xfffffff0); !strings.Contains(err.Error(), "main thread") {
					done <- err
					return
				}
			case "job":
				job, err := proctree.NewJob()
				if err == nil {
					err = proctree.KillJob(job, time.Second)
					windows.CloseHandle(job)
				}
				if err != nil {
					done <- err
					return
				}
			case "exec":
				if err := exec.Command("cmd.exe", "/c", "exit 0").Run(); err != nil {
					done <- err
					return
				}
			}
			done <- nil
		}()
		if err := <-done; err != nil {
			t.Fatal(err)
		}
	}
	close(stop)
	t.Logf("PROBE %s: %d rounds", kind, n)
}
