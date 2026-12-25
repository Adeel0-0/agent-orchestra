package parity

import (
	"bytes"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"
)

// These tests run the real `chat` command of both programs. PATH holds nothing but the made-up
// agents of playertool, and OpenRouter is never asked for, so no real agent, key or account can
// be reached.

// chats is one place to chat: the made-up agents and a project.
type chats struct {
	agents, project, recordings string
}

func newChats(t *testing.T) chats {
	t.Helper()
	recordings, err := filepath.Abs(filepath.Join("..", "..", "internal", "players", "testdata"))
	if err != nil {
		t.Fatal(err)
	}
	project := filepath.Join(t.TempDir(), "my project é")
	if err := os.MkdirAll(filepath.Join(project, "inner"), 0o755); err != nil {
		t.Fatal(err)
	}
	return chats{fakeCLIs(t), project, recordings}
}

// recording is a line for the environment: what the made-up agent says.
func (c chats) recording(name string) string {
	return "PLAYER_FIXTURE=" + filepath.Join(c.recordings, name)
}

// command is `chat` with args, and the file that gets what the agent was asked.
func (c chats) command(t *testing.T, program string, env, args []string) (cmd *exec.Cmd, log string) {
	t.Helper()
	log = filepath.Join(t.TempDir(), "log.jsonl")
	cmd = exec.Command(program, append([]string{"chat"}, args...)...)
	cmd.Dir, cmd.WaitDelay = c.project, 5*time.Second
	cmd.Env = shutOut(t.TempDir(), c.agents, append([]string{"PLAYER_LOG=" + log}, env...)...)
	return cmd, log
}

// asked is what the agent was asked, with "codex-<random>-" replaced.
func asked(t *testing.T, log string) string {
	t.Helper()
	data, err := os.ReadFile(log)
	if err != nil && !os.IsNotExist(err) {
		t.Fatal(err)
	}
	return "--- asked\n" + strings.ReplaceAll(string(data), "\r\n", "\n")
}

func TestChatMatches(t *testing.T) {
	ref, cand := program(t, referenceEnv), program(t, candidateEnv)
	c := newChats(t)
	exec := "ORCHESTRA_CODEX_TRANSPORT=exec"
	edit, pong, tool := c.recording("codex_edit.jsonl"), c.recording("agy_pong.jsonl"), c.recording("claude_tool.jsonl")
	for name, run := range map[string]struct {
		args  []string
		env   []string
		stdin string
		want  []string
	}{
		"one turn":           {args: []string{"-a", "claude", "fix", "this & that"}, env: []string{tool}, want: []string{"exit status 0", "--resume", " > "}},
		"one turn as JSON":   {args: []string{"-a", "claude", "--json", "hi"}, env: []string{tool}, want: []string{"exit status 0", `{"type": "session.started"`}},
		"codex exec":         {args: []string{"hi", "-m", "gpt-5", "-p", "full"}, env: []string{exec, edit}, want: []string{"a.txt", "tokens"}},
		"codex exec as JSON": {args: []string{"--json", "hi"}, env: []string{exec, edit}, want: []string{`"file.changed"`}},
		"a failed turn":      {args: []string{"hi"}, env: []string{exec, c.recording("codex_error.jsonl"), "PLAYER_EXIT=1"}, want: []string{"exit status 1", "error: "}},
		"a denied tool":      {args: []string{"-a", "antigravity", "-p", "read-only", "hi"}, env: []string{c.recording("agy_denied.jsonl")}, want: []string{"--- stderr"}},
		// The app server asks for approvals, which nobody can give here.
		"approvals":            {args: []string{"hi"}, stdin: "y\ny\n", want: []string{"  ? ", "Status shows a.txt."}},
		"approvals as JSON":    {args: []string{"--json", "hi"}, want: []string{`"permission.requested"`}},
		"a failed app server":  {args: []string{"hi"}, env: []string{"PLAYER_SCRIPT=failed"}, want: []string{"exit status 1", "usage limit"}},
		"continued":            {args: []string{"-a", "claude", "-r", "779a99ae-8bc5", "-C", "inner", "go on"}, env: []string{tool}, want: []string{"779a99ae-8bc5"}},
		"another folder":       {args: []string{"-C", "inner", "hi"}, want: []string{`inner","sandbox"`}},
		"prompt from stdin":    {args: []string{"-a", "antigravity", "-"}, env: []string{pong}, stdin: "two\r\nlines é\n", want: []string{`two\\r\\nlines é\\n`}},
		"nothing from stdin":   {args: []string{"-a", "antigravity", "-"}, env: []string{pong}, want: []string{`--- asked`}},
		"an empty prompt":      {args: []string{"-a", "antigravity", ""}, env: []string{pong}, want: []string{`--- asked`}},
		"a conversation":       {args: []string{"-a", "antigravity"}, env: []string{pong}, stdin: "/session\n\n  ping \r\n/session\nagain\n/quit\nnever\n", want: []string{"exit status 0", "(none yet)", "[edit]", "/exit to quit", `again`}},
		"a conversation, JSON": {args: []string{"-a", "claude", "--json", "-p", "read-only"}, env: []string{tool}, stdin: "one\ntwo", want: []string{"[read-only]", `"type": "text.delta"`}},
		"no input":             {want: []string{"exit status 0", "\n> \n"}},
		"not logged in":        {args: []string{"-a", "claude", "hi"}, env: []string{"PLAYER_LOGGED_OUT=1"}, want: []string{"exit status 2", "not logged in", "fix: "}},
		"not installed":        {args: []string{"-a", "claude", "hi"}, env: []string{"PATH=" + c.project}, want: []string{"exit status 2", "not installed", "fix: "}},
		"unknown agent":        {args: []string{"-a", "nope", "hi"}, want: []string{"exit status 2", "Unknown player 'nope'"}},
		"an unsafe session":    {args: []string{"-r", "a b", "hi"}, want: []string{"exit status 2", "refusing to resume"}},
		"not a folder":         {args: []string{"-C", "missing", "hi"}, want: []string{"exit status 2", "Not a folder: "}},
	} {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			shows := func(program string) string {
				cmd, log := c.command(t, program, run.env, run.args)
				var stdout, stderr bytes.Buffer
				cmd.Stdin, cmd.Stdout, cmd.Stderr = strings.NewReader(run.stdin), &stdout, &stderr
				if err := cmd.Start(); err != nil {
					t.Fatal(err)
				}
				timer := time.AfterFunc(stepTimeout, func() { cmd.Process.Kill() })
				defer timer.Stop()
				cmd.Wait()
				return nonce.ReplaceAllString(fmt.Sprintf("%s\n%s--- stderr\n%s%s", cmd.ProcessState,
					stdout.String(), stderr.String(), asked(t, log)), "codex-NONCE-")
			}
			want, got := shows(ref), shows(cand)
			for _, part := range run.want {
				if !strings.Contains(want, part) {
					t.Errorf("the reference's result has no %q:\n%s", part, want)
				}
			}
			if got != want {
				t.Errorf("%s\nreference:\n%s", got, want)
			}
		})
	}
}

// Ctrl+C during the only turn: the agent is stopped, and the exit code says so.
func TestChatInterruptedMatches(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("Windows can't send Ctrl+C to one program only")
	}
	ref, cand := program(t, referenceEnv), program(t, candidateEnv)
	c := newChats(t)
	for name, run := range map[string]struct {
		args, env []string
		started   string
	}{
		"a CLI":         {[]string{"-a", "claude", "--json", "hi"}, []string{c.recording("claude_tool.jsonl"), "PLAYER_HANG=1"}, "session.started"},
		"an app server": {[]string{"hi"}, []string{"PLAYER_SCRIPT=cancel"}, "working"},
	} {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			shows := func(program string) string {
				cmd, log := c.command(t, program, run.env, run.args)
				var stderr bytes.Buffer
				cmd.Stderr = &stderr
				out, err := cmd.StdoutPipe()
				if err != nil {
					t.Fatal(err)
				}
				if err := cmd.Start(); err != nil {
					t.Fatal(err)
				}
				timer := time.AfterFunc(stepTimeout, func() { cmd.Process.Kill() })
				defer timer.Stop()
				var stdout strings.Builder
				for buf := make([]byte, 4096); !strings.Contains(stdout.String(), run.started); {
					n, err := out.Read(buf)
					stdout.Write(buf[:n])
					if err != nil {
						t.Fatalf("it ended with %q", stdout.String())
					}
				}
				cmd.Process.Signal(os.Interrupt)
				rest, _ := io.ReadAll(out)
				cmd.Wait()
				return fmt.Sprintf("%s\n%s%s--- stderr\n%s%s", cmd.ProcessState, stdout.String(), rest, stderr.String(), asked(t, log))
			}
			want, got := shows(ref), shows(cand)
			if !strings.HasPrefix(want, "exit status 130\n") {
				t.Errorf("the reference wasn't stopped:\n%s", want)
			}
			if got != want {
				t.Errorf("%s\nreference:\n%s", got, want)
			}
		})
	}
}
