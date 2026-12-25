// Command playertool runs the agent CLI players with the real Go code, so the
// comparison suite can run it next to the matching Rust program (see players_test.go
// and crates/orchestra/examples/player_tool.rs). It is a test tool: it is never built
// into a release.
//
//	playertool map <player> <fixture> <cwd> <exit> <stderr>
//	    feeds each line of a recorded run to the player's mapper, then ends the run
//	    with the exit code and stderr; prints each event as a JSON line, then
//	    "session <id>"
//	playertool turn <player> <permission> <model> <session> <cwd> [cancel]
//	    runs one turn of the registered player with the prompt "fix & test", printing
//	    each event as a JSON line; answers permission requests from inside the event
//	    callback (allow the first, deny the rest); with "cancel", cancels the turn at
//	    its first session.started or text.delta event. Then prints "send: <error>",
//	    "session: <id>" and "cleanup: <error>" ("<nil>" when there is none)
//	playertool display
//	    reads a JSON array of Codex command lines on stdin and prints the JSON array
//	    of what players.DisplayCommand shows for each
//
// Fake agent CLI: when this program is started as claude, codex or agy (a copy with
// that name, found on PATH by the player), it plays the CLI instead. It uses only the
// standard library, so the Go build can be the fake for both languages:
//
//	<cli> app-server   a scripted `codex app-server` (PLAYER_SCRIPT: "" for the full
//	                   round trip, "cancel", or "ignore" for a server that ignores the
//	                   requested permissions); every line it reads goes to PLAYER_LOG
//	<cli> [args...]    reads stdin, appends {"argv": args, "stdin": stdin} to PLAYER_LOG,
//	                   prints PLAYER_FIXTURE, writes "fake stderr line" on stderr and
//	                   exits with PLAYER_EXIT; with PLAYER_HANG set it prints only the
//	                   fixture's first line, then sleeps for a minute
//	<cli> --version, login status, auth status
//	                   what a health check runs: prints a version, and exits with 1 when
//	                   PLAYER_LOGGED_OUT is set and the login is asked for
//
// Wrong arguments exit with 2.
package main

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/players"
	"github.com/Adeel0-0/agent-orchestra/internal/registry"
)

func main() {
	name := strings.TrimSuffix(filepath.Base(os.Args[0]), filepath.Ext(os.Args[0]))
	switch name {
	case "claude", "codex", "agy":
		if len(os.Args) > 1 && os.Args[1] == "app-server" {
			os.Exit(appServer())
		}
		os.Exit(fakeCLI(os.Args[1:]))
	}
	if len(os.Args) < 2 {
		os.Exit(2)
	}
	switch os.Args[1] {
	case "map":
		if len(os.Args) != 7 {
			os.Exit(2)
		}
		os.Exit(mapFixture(os.Args[2], os.Args[3], os.Args[4], os.Args[5], os.Args[6]))
	case "display":
		os.Exit(display())
	case "turn":
		if len(os.Args) < 7 {
			os.Exit(2)
		}
		os.Exit(turn(os.Args[2:7], len(os.Args) > 7 && os.Args[7] == "cancel"))
	}
	os.Exit(2)
}

func display() int {
	var commands []string
	data, err := io.ReadAll(os.Stdin)
	if err != nil || json.Unmarshal(data, &commands) != nil {
		return 2
	}
	shown := make([]string, len(commands))
	for i, c := range commands {
		shown[i] = players.DisplayCommand(c)
	}
	out, err := json.Marshal(shown)
	if err != nil {
		return 1
	}
	fmt.Println(string(out))
	return 0
}

func printEvent(e players.Event) {
	line, err := json.Marshal(e.ToMap())
	if err != nil {
		line = []byte("marshal: " + err.Error())
	}
	fmt.Println(string(line))
}

func newMapper(player, cwd string) players.Mapper {
	switch player {
	case "claude":
		return players.NewClaudeMapper(cwd)
	case "codex":
		return players.NewCodexMapper(cwd)
	case "antigravity":
		return players.NewAntigravityMapper(cwd)
	}
	return nil
}

func mapFixture(player, fixture, cwd, exit, stderr string) int {
	m := newMapper(player, cwd)
	code, err := strconv.Atoi(exit)
	if m == nil || err != nil {
		return 2
	}
	data, err := os.ReadFile(fixture)
	if err != nil {
		fmt.Println("error:", err)
		return 1
	}
	for _, line := range strings.Split(string(data), "\n") {
		line = strings.TrimSpace(line)
		if line == "" {
			continue
		}
		var obj map[string]any
		if json.Unmarshal([]byte(line), &obj) != nil {
			continue
		}
		for _, e := range m.Feed(obj) {
			printEvent(e)
		}
	}
	for _, e := range m.Finish(code, stderr) {
		printEvent(e)
	}
	fmt.Println("session", m.SessionID())
	return 0
}

func turn(args []string, cancelAtStart bool) int {
	spec, err := registry.Get(args[0])
	if err != nil {
		fmt.Println("error:", err)
		return 0
	}
	p, err := spec.New(players.Options{Permission: args[1], Model: args[2], SessionID: args[3], Cwd: args[4]})
	if err != nil {
		fmt.Println("error:", err)
		return 0
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	answered := false
	err = p.Send(ctx, "fix & test", func(e players.Event) {
		printEvent(e)
		if e.Type == players.PermissionRequested {
			if err := p.AnswerPermission(e.Str("request_id"), !answered); err != nil {
				fmt.Println("answer:", err)
			}
			answered = true
		}
		if cancelAtStart && (e.Type == players.SessionStarted || e.Type == players.TextDelta) {
			cancel()
		}
	})
	fmt.Printf("send: %v\n", err)
	fmt.Printf("session: %s\n", p.SessionID())
	fmt.Printf("cleanup: %v\n", p.Cleanup())
	return 0
}

// fakeCLI plays a one-shot agent CLI.
func fakeCLI(args []string) int {
	switch strings.Join(args, " ") {
	case "--version":
		fmt.Println("fake 1.0")
		return 0
	case "login status", "auth status":
		if os.Getenv("PLAYER_LOGGED_OUT") != "" {
			return 1
		}
		return 0
	}
	stdin, _ := io.ReadAll(os.Stdin)
	if args == nil {
		args = []string{}
	}
	logLine(map[string]any{"argv": args, "stdin": string(stdin)})
	data, err := os.ReadFile(os.Getenv("PLAYER_FIXTURE"))
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		return 2
	}
	if os.Getenv("PLAYER_HANG") != "" {
		first, _, _ := strings.Cut(string(data), "\n")
		fmt.Println(first)
		time.Sleep(time.Minute)
		return 0
	}
	os.Stdout.Write(data)
	fmt.Fprintln(os.Stderr, "fake stderr line")
	code, _ := strconv.Atoi(os.Getenv("PLAYER_EXIT"))
	return code
}

var logMu sync.Mutex

func logLine(v any) {
	data, _ := json.Marshal(v)
	logRaw(string(data))
}

func logRaw(line string) {
	logMu.Lock()
	defer logMu.Unlock()
	f, err := os.OpenFile(os.Getenv("PLAYER_LOG"), os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o644)
	if err != nil {
		return
	}
	defer f.Close()
	fmt.Fprintln(f, line)
}

// appServer plays `codex app-server` with the message shapes of codex-cli 0.166.0.
func appServer() int {
	in := bufio.NewScanner(os.Stdin)
	in.Buffer(make([]byte, 1<<20), 1<<24)
	recv := func() map[string]any {
		if !in.Scan() {
			os.Exit(0)
		}
		logRaw(in.Text())
		var msg map[string]any
		json.Unmarshal(in.Bytes(), &msg)
		return msg
	}
	send := func(msg map[string]any) {
		msg["jsonrpc"] = "2.0"
		data, _ := json.Marshal(msg)
		fmt.Println(string(data))
	}
	notify := func(method string, params map[string]any) {
		send(map[string]any{"method": method, "params": params})
	}
	script := os.Getenv("PLAYER_SCRIPT")
	init := recv()
	send(map[string]any{"id": init["id"], "result": map[string]any{"userAgent": "fake"}})
	recv() // initialized
	thread := recv()
	params, _ := thread["params"].(map[string]any)
	cwd, _ := params["cwd"].(string)
	sandbox := map[any]string{"read-only": "readOnly", "workspace-write": "workspaceWrite",
		"danger-full-access": "dangerFullAccess"}[params["sandbox"]]
	policy := params["approvalPolicy"]
	if script == "ignore" {
		sandbox, policy = "dangerFullAccess", "never"
	}
	send(map[string]any{"id": thread["id"], "result": map[string]any{"thread": map[string]any{"id": "thread-1"},
		"model": "gpt-test", "approvalPolicy": policy, "sandbox": map[string]any{"type": sandbox}}})
	if script == "ignore" {
		for {
			recv()
		}
	}
	turnReq := recv()
	send(map[string]any{"id": turnReq["id"], "result": map[string]any{"turn": map[string]any{"id": "turn-1", "status": "inProgress"}}})
	if script == "cancel" {
		notify("item/agentMessage/delta", map[string]any{"itemId": "m1", "delta": "working"})
		for {
			recv()
		}
	}
	cmd := `"powershell.exe" -Command 'git status --short'`
	notify("item/started", map[string]any{"item": map[string]any{"type": "commandExecution", "id": "exec-1", "command": cmd}})
	send(map[string]any{"id": 0, "method": "item/commandExecution/requestApproval", "params": map[string]any{
		"threadId": "thread-1", "turnId": "turn-1", "itemId": "exec-1", "command": cmd, "cwd": cwd,
		"networkApprovalContext": map[string]any{"host": "example.com"}}})
	recv() // the answer
	notify("item/commandExecution/outputDelta", map[string]any{"itemId": "exec-1", "delta": "?? a.txt\n"})
	notify("item/completed", map[string]any{"item": map[string]any{"type": "commandExecution", "id": "exec-1",
		"status": "completed", "exitCode": 0}})
	change := map[string]any{"type": "fileChange", "id": "fc-1", "changes": []any{
		map[string]any{"path": filepath.Join(cwd, "notes", "x.txt"), "kind": map[string]any{"type": "add"}},
		map[string]any{"path": filepath.Join(filepath.Dir(cwd), "elsewhere.txt"), "kind": map[string]any{"type": "update"}},
	}}
	notify("item/started", map[string]any{"item": change})
	send(map[string]any{"id": "s<1>", "method": "item/fileChange/requestApproval", "params": map[string]any{
		"threadId": "thread-1", "turnId": "turn-1", "itemId": "fc-1", "reason": "edit notes"}})
	recv() // the answer
	change["status"] = "completed"
	notify("item/completed", map[string]any{"item": change})
	send(map[string]any{"id": 7, "method": "item/fileChange/requestApproval", "params": map[string]any{
		"itemId": "fc-9", "grantRoot": filepath.Dir(cwd)}})
	recv() // declined by the player itself
	send(map[string]any{"id": "q1", "method": "item/tool/requestUserInput", "params": map[string]any{}})
	recv() // refused
	notify("item/reasoning/summaryTextDelta", map[string]any{"delta": "thinking"})
	notify("item/agentMessage/delta", map[string]any{"itemId": "m1", "delta": "Status shows a.txt."})
	notify("error", map[string]any{"error": map[string]any{"message": "retrying"}})
	notify("thread/tokenUsage/updated", map[string]any{"tokenUsage": map[string]any{
		"last": map[string]any{"inputTokens": 100, "outputTokens": 7, "cachedInputTokens": 40}}})
	turn := map[string]any{"id": "turn-1", "status": "completed"}
	if script == "failed" {
		turn = map[string]any{"id": "turn-1", "status": "failed", "error": map[string]any{"message": "You've hit your usage limit."}}
	}
	notify("turn/completed", map[string]any{"threadId": "thread-1", "turn": turn})
	for {
		recv()
	}
}
