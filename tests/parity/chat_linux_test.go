package parity

import (
	"fmt"
	"strings"
	"syscall"
	"testing"
	"time"
)

// Chats on a terminal of their own: colors, approvals and Ctrl+C typed by the user.
func TestChatOnATerminalMatches(t *testing.T) {
	ref, cand := program(t, referenceEnv), program(t, candidateEnv)
	c := newChats(t)
	// Each step waits until the screen shows something new, then types.
	type step struct{ shows, types string }
	for name, run := range map[string]struct {
		args, env []string
		steps     []step
		want      []string
	}{
		"approved and denied": {args: []string{"hi"}, steps: []step{{"[y/N] ", "Yes\n"}, {"[y/N] ", "nope\n"}},
			want: []string{"exit status 1", "\x1b[36m  > ", "[y/N] Yes", "tokens"}},
		"no colors": {args: []string{"hi"}, env: []string{"NO_COLOR=1"}, steps: []step{{"[y/N] ", "\n"}, {"[y/N] ", "y\n"}},
			want: []string{"exit status 1", "\n  > "}},
		"Ctrl+C at a question": {args: []string{"hi"}, steps: []step{{"[y/N] ", "\x03"}},
			want: []string{"exit status 130", "[stopped]"}},
		"Ctrl+C in a conversation": {env: []string{"PLAYER_SCRIPT=cancel"},
			steps: []step{{"\n> ", "one\n"}, {"working", "\x03"}, {"[stopped]", ""}, {"\n> ", "/session\n"}, {"\n> ", "two\n"}, {"working", "\x03"}, {"[stopped]", ""}, {"\n> ", "\x03"}},
			want:  []string{"exit status 0", "/exit to quit", "thread-1"}},
		"the end of the input after a part of a line": {args: []string{"-a", "antigravity"}, env: []string{c.recording("agy_pong.jsonl")},
			steps: []step{{"\n> ", "ping\x04\x04"}}, want: []string{"exit status 0", "pong"}},
		"the end of the input": {steps: []step{{"\n> ", "\x04"}}, want: []string{"exit status 0"}},
	} {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			shows := func(program string) string {
				cmd, log := c.command(t, program, run.env, run.args)
				user, terminal := openTerminal(t)
				screen, closed := watch(user)
				cmd.Stdin, cmd.Stdout, cmd.Stderr = terminal, terminal, terminal
				cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true, Setctty: true}
				if err := cmd.Start(); err != nil {
					t.Fatal(err)
				}
				timer := time.AfterFunc(stepTimeout, func() { cmd.Process.Kill() })
				defer timer.Stop()
				seen := 0
				for _, s := range run.steps {
					for until := time.Now().Add(stepTimeout); ; time.Sleep(5 * time.Millisecond) {
						if at := strings.Index(screen()[seen:], s.shows); at >= 0 {
							seen += at + len(s.shows)
							break
						}
						if time.Now().After(until) {
							t.Fatalf("%s never showed %q: %q", program, s.shows, screen())
						}
					}
					if _, err := user.WriteString(s.types); err != nil {
						t.Fatal(err)
					}
				}
				cmd.Wait()
				terminal.Close()
				<-closed
				requests := asked(t, log)
				if name == "Ctrl+C at a question" {
					// The agent may or may not still get the "no": Go differs from itself here.
					if strings.Contains(requests, "accept") {
						t.Errorf("%s allowed it: %s", program, requests)
					}
					requests = ""
				}
				return nonce.ReplaceAllString(fmt.Sprintf("%s\n%s\n%s", cmd.ProcessState, screen(), requests), "codex-NONCE-")
			}
			want, got := shows(ref), shows(cand)
			for _, part := range run.want {
				if !strings.Contains(want, part) {
					t.Errorf("the reference's result has no %q:\n%q", part, want)
				}
			}
			if got != want {
				t.Errorf("%q\nreference:\n%q", got, want)
			}
		})
	}
}
