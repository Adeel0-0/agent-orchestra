//go:build !windows

package main

import (
	"bufio"
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"
)

// These tests end the real program in every way a terminal or `kill` can, and look whether
// the agent it started is gone. The agent is a shell script, the only program on PATH, so
// no real agent, key or account can be reached.

const stopLimit = 20 * time.Second

// hangingAgent is a `claude` that says "working", again whenever the file `more` exists, and
// never ends.
const hangingAgent = `#!/bin/sh
case "$1 $2" in
"--version "*) echo "fake 1.0"; exit 0 ;;
"auth status") exit 0 ;;
esac
echo '{"type":"system","subtype":"init","session_id":"s-1","model":"m"}'
echo '{"type":"assistant","message":{"content":[{"type":"text","text":"working"}]}}'
echo $$ > "$HOME/pid.new"
/bin/mv "$HOME/pid.new" "$HOME/pid"
while :; do
  [ -e "$HOME/more" ] && echo '{"type":"assistant","message":{"content":[{"type":"text","text":"more"}]}}'
  /bin/sleep 0.05
done
`

// stopping is `orchestra` with the hanging agent.
type stopping struct {
	t      *testing.T
	home   string
	cmd    *exec.Cmd
	stdin  io.WriteCloser
	stdout io.ReadCloser
	stderr bytes.Buffer
}

func startStopping(t *testing.T, args ...string) *stopping {
	t.Helper()
	s := &stopping{t: t, home: t.TempDir()}
	tools := filepath.Join(s.home, "tools")
	if err := os.MkdirAll(filepath.Join(s.home, "project"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(tools, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(tools, "claude"), []byte(hangingAgent), 0o755); err != nil {
		t.Fatal(err)
	}
	s.cmd = exec.Command(args[0], args[1:]...)
	s.cmd.Dir, s.cmd.Stderr, s.cmd.WaitDelay = filepath.Join(s.home, "project"), &s.stderr, time.Second
	s.cmd.Env = []string{"HOME=" + s.home, "PATH=" + tools, "DBUS_SESSION_BUS_ADDRESS=unix:path=" + s.home + "/no-bus"}
	var err error
	if s.stdin, err = s.cmd.StdinPipe(); err != nil {
		t.Fatal(err)
	}
	if s.stdout, err = s.cmd.StdoutPipe(); err != nil {
		t.Fatal(err)
	}
	if err := s.cmd.Start(); err != nil {
		t.Fatal(err)
	}
	timer := time.AfterFunc(stopLimit, func() { s.cmd.Process.Kill() })
	t.Cleanup(func() {
		timer.Stop()
		s.cmd.Process.Kill()
		s.cmd.Wait()
		if pid := s.agent(); pid > 1 {
			syscall.Kill(-pid, syscall.SIGKILL)
		}
	})
	return s
}

// agent is the running agent's process id, or 0.
func (s *stopping) agent() int {
	data, _ := os.ReadFile(filepath.Join(s.home, "pid"))
	pid, _ := strconv.Atoi(strings.TrimSpace(string(data)))
	return pid
}

// running says whether anything in the process group is alive. A killed process that its new
// parent hasn't collected yet (a zombie) isn't; only Linux says which are.
func running(group int) bool {
	if err := syscall.Kill(-group, 0); errors.Is(err, syscall.ESRCH) {
		return false
	}
	stats, _ := filepath.Glob("/proc/[0-9]*/stat")
	for _, path := range stats {
		data, _ := os.ReadFile(path)
		_, rest, _ := strings.Cut(string(data), ") ") // pid (name) state parent group
		if f := strings.Fields(rest); len(f) > 2 && f[2] == strconv.Itoa(group) && f[0] != "Z" && f[0] != "X" {
			return true
		}
	}
	return len(stats) == 0
}

func (s *stopping) waitForAgent() {
	s.t.Helper()
	for until := time.Now().Add(stopLimit); s.agent() == 0; time.Sleep(5 * time.Millisecond) {
		if time.Now().After(until) {
			s.t.Fatalf("no agent: %s", s.stderr.String())
		}
	}
}

// ends waits for the program and returns its exit code, as a shell shows it. The agent must
// be gone by then.
func (s *stopping) ends() int {
	s.t.Helper()
	s.cmd.Wait()
	if pid := s.agent(); pid != 0 && running(pid) {
		s.t.Errorf("the agent is still running after %s", s.cmd.ProcessState)
	}
	status := s.cmd.ProcessState.Sys().(syscall.WaitStatus)
	if status.Signaled() {
		return 128 + int(status.Signal())
	}
	return status.ExitStatus()
}

// Under nohup these tests' programs would ignore SIGHUP too.
func skipIfIgnored(t *testing.T, sig os.Signal) {
	t.Helper()
	if signal.Ignored(sig) {
		t.Skipf("%v is ignored here", sig)
	}
}

// A conversation whose output is full (a paused pager) still ends at the prompt.
func TestASignalEndsABlockedPrompt(t *testing.T) {
	s := startStopping(t, goBinary, "chat", "-a", "claude")
	go io.WriteString(s.stdin, strings.Repeat("/session\n", 20000)) // "(none yet)" fills the pipe
	time.Sleep(500 * time.Millisecond)
	s.cmd.Process.Signal(syscall.SIGTERM)
	started := time.Now()
	if code := s.ends(); code != 128+int(syscall.SIGTERM) || time.Since(started) > 10*time.Second {
		t.Errorf("exit %d after %v", code, time.Since(started))
	}
}

var stopSignals = map[string]syscall.Signal{"terminated": syscall.SIGTERM, "hung up": syscall.SIGHUP, "Ctrl+\\": syscall.SIGQUIT}

func TestASignalStopsTheAgentOfAChat(t *testing.T) {
	for name, sig := range stopSignals {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			skipIfIgnored(t, sig)
			s := startStopping(t, goBinary, "chat", "-a", "claude", "hi")
			go io.Copy(io.Discard, s.stdout)
			s.waitForAgent()
			s.cmd.Process.Signal(sig)
			if code := s.ends(); code != 128+int(sig) {
				t.Errorf("exit %d: %s", code, s.stderr.String())
			}
		})
	}
}

// In a conversation Ctrl+C only stops the turn; the others end the program too.
func TestASignalEndsAConversation(t *testing.T) {
	for name, sig := range stopSignals {
		for _, during := range []string{"a turn", "the prompt"} {
			t.Run(name+" at "+during, func(t *testing.T) {
				t.Parallel()
				skipIfIgnored(t, sig)
				s := startStopping(t, goBinary, "chat", "-a", "claude")
				out := bufio.NewReader(s.stdout)
				if _, err := out.ReadString('>'); err != nil {
					t.Fatalf("no prompt: %v %s", err, s.stderr.String())
				}
				go io.Copy(io.Discard, out)
				if during == "a turn" {
					io.WriteString(s.stdin, "hi\n")
					s.waitForAgent()
				}
				s.cmd.Process.Signal(sig)
				if code := s.ends(); code != 128+int(sig) {
					t.Errorf("exit %d: %s", code, s.stderr.String())
				}
			})
		}
	}
}

// `chat | head`: the next write finds nobody.
func TestAClosedOutputStopsTheAgentOfAChat(t *testing.T) {
	s := startStopping(t, goBinary, "chat", "-a", "claude", "hi")
	s.waitForAgent()
	s.stdout.Close()
	if err := os.WriteFile(filepath.Join(s.home, "more"), nil, 0o644); err != nil {
		t.Fatal(err)
	}
	if code := s.ends(); code != 128+int(syscall.SIGPIPE) {
		t.Errorf("exit %d: %s", code, s.stderr.String())
	}
}

// Started by nohup, the program goes on without its terminal.
func TestNohupStillWorks(t *testing.T) {
	s := startStopping(t, "/bin/sh", "-c", `trap "" HUP; exec "$0" "$@"`, goBinary, "chat", "-a", "claude", "hi")
	go io.Copy(io.Discard, s.stdout)
	s.waitForAgent()
	s.cmd.Process.Signal(syscall.SIGHUP)
	time.Sleep(300 * time.Millisecond)
	if !running(s.agent()) {
		t.Error("the agent was stopped")
	}
	s.cmd.Process.Signal(syscall.SIGTERM)
	if code := s.ends(); code != 128+int(syscall.SIGTERM) {
		t.Errorf("exit %d: %s", code, s.stderr.String())
	}
}

// post sends a request to the server and returns the answer's id.
func post(t *testing.T, url, auth string, body map[string]any) string {
	t.Helper()
	data, _ := json.Marshal(body)
	req, err := http.NewRequest("POST", url, bytes.NewReader(data))
	if err != nil {
		t.Fatal(err)
	}
	req.Header.Set("Authorization", auth)
	req.Header.Set("Content-Type", "application/json")
	res, err := (&http.Client{Timeout: stopLimit}).Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer res.Body.Close()
	text, _ := io.ReadAll(res.Body)
	var answer struct{ ID string }
	json.Unmarshal(text, &answer)
	if res.StatusCode >= 300 {
		t.Fatalf("%d: %s", res.StatusCode, text)
	}
	return answer.ID
}

func TestASignalStopsTheAgentsOfTheServer(t *testing.T) {
	for name, c := range map[string]struct {
		signal syscall.Signal
		closed bool // nobody reads the output any more, as after Ctrl+C in `serve 2>&1 | tee log`
	}{
		"Ctrl+C, closed output": {syscall.SIGINT, true},
		"terminated":            {syscall.SIGTERM, false},
		"hung up":               {syscall.SIGHUP, true},
		"Ctrl+\\":               {syscall.SIGQUIT, false},
	} {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			skipIfIgnored(t, c.signal)
			s := startStopping(t, goBinary, "serve", "--data-dir", "data")
			out := bufio.NewReader(s.stdout)
			var lines [3]string
			for i := range lines {
				var err error
				if lines[i], err = out.ReadString('\n'); err != nil {
					t.Fatalf("%v: %s", err, s.stderr.String())
				}
			}
			api := strings.TrimSpace(strings.TrimPrefix(lines[0], "Orchestra API: ")) + "/api/"
			auth := strings.TrimSpace(strings.TrimPrefix(lines[1], "Authorization: "))
			project := post(t, api+"projects", auth, map[string]any{"path": s.cmd.Dir})
			session := post(t, api+"projects/"+project+"/sessions", auth, map[string]any{"player": "claude"})
			post(t, api+"sessions/"+session+"/messages", auth, map[string]any{"prompt": "hi"})
			s.waitForAgent()
			if c.closed {
				s.stdout.Close()
			} else {
				go io.Copy(io.Discard, out)
			}
			s.cmd.Process.Signal(c.signal)
			if code := s.ends(); code != 0 {
				t.Errorf("exit %d: %s", code, s.stderr.String())
			}
		})
	}
}

// The daemon runs programs too; it ends as after Ctrl+C.
func TestASignalStopsTheDaemon(t *testing.T) {
	for name, sig := range stopSignals {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			skipIfIgnored(t, sig)
			s := startStopping(t, goBinary, "start")
			out := bufio.NewReader(s.stdout)
			if _, err := out.ReadString('\n'); err != nil {
				t.Fatalf("%v: %s", err, s.stderr.String())
			}
			go io.Copy(io.Discard, out)
			s.cmd.Process.Signal(sig)
			if code := s.ends(); code != 0 {
				t.Errorf("exit %d: %s", code, s.stderr.String())
			}
		})
	}
}
