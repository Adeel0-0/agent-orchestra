package parity

import (
	"bufio"
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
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

// These tests end both real programs in every way a terminal or `kill` can, and look whether
// what they started is gone (Go: cmd/orchestra/stop_unix_test.go). The agent is a shell script,
// the only program on PATH, so no real agent, key or account can be reached.

// hangingAgent is a `claude` that says "working", again whenever the file `more` exists, and
// never ends. As `verify` it is the project's Verify command.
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

// stopping is one program with the hanging agent.
type stopping struct {
	t      *testing.T
	home   string
	cmd    *exec.Cmd
	stdin  io.WriteCloser
	stdout io.ReadCloser
	stderr bytes.Buffer
}

func startStopping(t *testing.T, config string, args ...string) *stopping {
	t.Helper()
	s := &stopping{t: t, home: t.TempDir()}
	project, tools := filepath.Join(s.home, "project"), filepath.Join(s.home, "tools")
	for _, dir := range []string{project, tools} {
		if err := os.Mkdir(dir, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.WriteFile(filepath.Join(tools, "claude"), []byte(hangingAgent), 0o755); err != nil {
		t.Fatal(err)
	}
	if config != "" {
		if err := os.WriteFile(filepath.Join(project, "orchestra.json"), []byte(config), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	s.cmd = exec.Command(args[0], args[1:]...)
	s.cmd.Dir, s.cmd.Stderr, s.cmd.WaitDelay = project, &s.stderr, time.Second
	s.cmd.Env = append(shutOut(s.home, tools), "HOME="+s.home)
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
	timer := time.AfterFunc(stepTimeout, func() { s.cmd.Process.Kill() })
	t.Cleanup(func() {
		timer.Stop()
		s.cmd.Process.Kill()
		s.cmd.Wait()
		if pid := s.agent(); pid > 1 {
			if group, err := syscall.Getpgid(pid); err == nil && group > 1 && group != syscall.Getpgrp() {
				syscall.Kill(-group, syscall.SIGKILL)
			}
		}
	})
	return s
}

// agent is the process id of the agent or the Verify command, or 0.
func (s *stopping) agent() int {
	data, _ := os.ReadFile(filepath.Join(s.home, "pid"))
	pid, _ := strconv.Atoi(strings.TrimSpace(string(data)))
	return pid
}

func (s *stopping) waitForAgent() {
	s.t.Helper()
	for until := time.Now().Add(stepTimeout); s.agent() == 0; time.Sleep(5 * time.Millisecond) {
		if time.Now().After(until) {
			s.t.Fatalf("no agent: %s", s.stderr.String())
		}
	}
}

// alive says whether the process runs; a killed one that nobody collected yet (a zombie) doesn't.
func alive(pid int) bool {
	if errors.Is(syscall.Kill(pid, 0), syscall.ESRCH) {
		return false
	}
	data, err := os.ReadFile(fmt.Sprintf("/proc/%d/stat", pid))
	_, rest, _ := strings.Cut(string(data), ") ")
	return err == nil && !strings.HasPrefix(rest, "Z") && !strings.HasPrefix(rest, "X")
}

// ends waits for the program and says how it ended, as a shell shows it, and whether what it had
// started is gone.
func (s *stopping) ends() string {
	s.cmd.Wait()
	status := s.cmd.ProcessState.Sys().(syscall.WaitStatus)
	code := status.ExitStatus()
	if status.Signaled() {
		code = 128 + int(status.Signal())
	}
	left := "nothing left"
	if pid := s.agent(); pid != 0 && alive(pid) {
		left = "still running"
	}
	return fmt.Sprintf("exit %d, %s", code, left)
}

func (s *stopping) discard() { go io.Copy(io.Discard, s.stdout) }

// post sends a request to the server and returns the answer's id.
func (s *stopping) post(url, auth string, body map[string]any) string {
	s.t.Helper()
	data, _ := json.Marshal(body)
	req, err := http.NewRequest("POST", url, bytes.NewReader(data))
	if err != nil {
		s.t.Fatal(err)
	}
	req.Header.Set("Authorization", auth)
	req.Header.Set("Content-Type", "application/json")
	res, err := (&http.Client{Timeout: stepTimeout}).Do(req)
	if err != nil {
		s.t.Fatal(err)
	}
	defer res.Body.Close()
	text, _ := io.ReadAll(res.Body)
	if res.StatusCode >= 300 {
		s.t.Fatalf("%d: %s", res.StatusCode, text)
	}
	var answer struct{ ID string }
	json.Unmarshal(text, &answer)
	return answer.ID
}

// serving starts `serve` and makes a session; it returns the session's address.
func serving(t *testing.T, program, config string) (s *stopping, session, auth string) {
	t.Helper()
	s = startStopping(t, config, program, "serve", "--data-dir", "data")
	out := bufio.NewReader(s.stdout)
	var lines [3]string
	for i := range lines {
		var err error
		if lines[i], err = out.ReadString('\n'); err != nil {
			t.Fatalf("%v: %s", err, s.stderr.String())
		}
	}
	api := strings.TrimSpace(strings.TrimPrefix(lines[0], "Orchestra API: ")) + "/api/"
	auth = strings.TrimSpace(strings.TrimPrefix(lines[1], "Authorization: "))
	project := s.post(api+"projects", auth, map[string]any{"path": s.cmd.Dir})
	id := s.post(api+"projects/"+project+"/sessions", auth, map[string]any{"player": "claude"})
	return s, api + "sessions/" + id, auth
}

func TestSignalsStopWhatIsRunning(t *testing.T) {
	ref, cand := program(t, referenceEnv), program(t, candidateEnv)
	const verify = `{"pipeline": {"verify_command": "claude"}}`
	chat := []string{"chat", "-a", "claude"}
	cases := map[string]struct {
		runs func(t *testing.T, program string, sig syscall.Signal) *stopping
		code func(sig syscall.Signal) int
	}{
		"one turn": {func(t *testing.T, program string, sig syscall.Signal) *stopping {
			s := startStopping(t, "", append(append([]string{program}, chat...), "hi")...)
			s.discard()
			s.waitForAgent()
			return s
		}, shellCode},
		"a turn in a conversation": {func(t *testing.T, program string, sig syscall.Signal) *stopping {
			s := startStopping(t, "", append([]string{program}, chat...)...)
			s.discard()
			io.WriteString(s.stdin, "hi\n")
			s.waitForAgent()
			return s
		}, shellCode},
		"the prompt": {func(t *testing.T, program string, sig syscall.Signal) *stopping {
			s := startStopping(t, "", append([]string{program}, chat...)...)
			if _, err := bufio.NewReader(s.stdout).ReadString('>'); err != nil {
				t.Fatalf("no prompt: %v %s", err, s.stderr.String())
			}
			s.discard()
			return s
		}, shellCode},
		"a blocked prompt": {func(t *testing.T, program string, sig syscall.Signal) *stopping {
			s := startStopping(t, "", append([]string{program}, chat...)...)
			go io.WriteString(s.stdin, strings.Repeat("/session\n", 20000)) // "(none yet)" fills the pipe
			time.Sleep(500 * time.Millisecond)
			return s
		}, shellCode},
		"a server's turn": {func(t *testing.T, program string, sig syscall.Signal) *stopping {
			s, session, auth := serving(t, program, "")
			s.post(session+"/messages", auth, map[string]any{"prompt": "hi"})
			s.waitForAgent()
			s.stdout.Close() // as after Ctrl+C in `serve | tee log`
			return s
		}, noCode},
		"a server's Verify": {func(t *testing.T, program string, sig syscall.Signal) *stopping {
			s, session, auth := serving(t, program, verify)
			s.post(session+"/review", auth, map[string]any{"action": "verify"})
			s.waitForAgent()
			return s
		}, noCode},
		"the daemon's Verify": {func(t *testing.T, program string, sig syscall.Signal) *stopping {
			s := startStopping(t, verify, program, "start", "--interval", "0.05")
			if _, err := bufio.NewReader(s.stdout).ReadString('\n'); err != nil {
				t.Fatalf("%v: %s", err, s.stderr.String())
			}
			s.discard()
			for until := time.Now().Add(stepTimeout); time.Now().Before(until); time.Sleep(5 * time.Millisecond) {
				if _, err := os.Stat(filepath.Join(s.cmd.Dir, ".orchestra", "daemon_cursor.json")); err == nil {
					break
				}
			}
			for _, args := range [][]string{{"claim", "T-1", "--agent", "a"}, {"release", "--agent", "a", "--status", "complete"}} {
				other := exec.Command(program, args...)
				other.Dir, other.Env = s.cmd.Dir, s.cmd.Env
				if out, err := other.CombinedOutput(); err != nil {
					t.Fatalf("%v: %v %s", args, err, out)
				}
			}
			s.waitForAgent()
			return s
		}, noCode},
	}
	for name, c := range cases {
		signals := []syscall.Signal{syscall.SIGTERM, syscall.SIGHUP, syscall.SIGQUIT}
		if name == "a server's turn" {
			signals = append(signals, syscall.SIGINT)
		}
		for _, sig := range signals {
			t.Run(name+", "+sig.String(), func(t *testing.T) {
				if signal.Ignored(sig) {
					t.Skipf("%v is ignored here", sig)
				}
				t.Parallel()
				want := fmt.Sprintf("exit %d, nothing left", c.code(sig))
				for _, program := range []string{ref, cand} {
					s := c.runs(t, program, sig)
					s.cmd.Process.Signal(sig)
					started := time.Now()
					if got := s.ends(); got != want {
						t.Errorf("%s: %s, want %s: %s", program, got, want, s.stderr.String())
					}
					if took := time.Since(started); took > stepTimeout/2 {
						t.Errorf("%s took %v", program, took)
					}
				}
			})
		}
	}
}

func shellCode(sig syscall.Signal) int { return 128 + int(sig) }
func noCode(syscall.Signal) int        { return 0 }

// `chat | head`: the next write finds nobody.
func TestAClosedOutputStopsTheAgent(t *testing.T) {
	for _, program := range []string{program(t, referenceEnv), program(t, candidateEnv)} {
		s := startStopping(t, "", program, "chat", "-a", "claude", "hi")
		s.waitForAgent()
		s.stdout.Close()
		if err := os.WriteFile(filepath.Join(s.home, "more"), nil, 0o644); err != nil {
			t.Fatal(err)
		}
		if got := s.ends(); got != "exit 141, nothing left" {
			t.Errorf("%s: %s: %s", program, got, s.stderr.String())
		}
	}
}

// Started by nohup, the programs go on without their terminal.
func TestNohupStillWorks(t *testing.T) {
	for _, program := range []string{program(t, referenceEnv), program(t, candidateEnv)} {
		s := startStopping(t, "", "/bin/sh", "-c", `trap "" HUP; exec "$0" "$@"`, program, "chat", "-a", "claude", "hi")
		s.discard()
		s.waitForAgent()
		s.cmd.Process.Signal(syscall.SIGHUP)
		time.Sleep(300 * time.Millisecond)
		if !alive(s.agent()) {
			t.Errorf("%s stopped the agent", program)
		}
		s.cmd.Process.Signal(syscall.SIGTERM)
		if got := s.ends(); got != "exit 143, nothing left" {
			t.Errorf("%s: %s: %s", program, got, s.stderr.String())
		}
	}
}

// Only an ignored SIGHUP stays ignored: a script starts its background jobs with SIGQUIT ignored,
// and another program may have left SIGTERM so.
func TestOtherIgnoredSignalsStillStopTheAgent(t *testing.T) {
	for _, program := range []string{program(t, referenceEnv), program(t, candidateEnv)} {
		for _, sig := range []syscall.Signal{syscall.SIGTERM, syscall.SIGQUIT} {
			s := startStopping(t, "", "/bin/sh", "-c", `trap "" TERM QUIT; exec "$0" "$@"`, program, "chat", "-a", "claude", "hi")
			s.discard()
			s.waitForAgent()
			s.cmd.Process.Signal(sig)
			if got, want := s.ends(), fmt.Sprintf("exit %d, nothing left", shellCode(sig)); got != want {
				t.Errorf("%s: %s, want %s: %s", program, got, want, s.stderr.String())
			}
		}
	}
}
