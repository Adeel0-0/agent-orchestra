// Command apptool runs the local app server with the real Go code, so the comparison
// suite can send the same HTTP requests to it and to the Rust server
// (crates/orchestra/examples/app_tool.rs). It is a test tool: it is never built into a
// release.
//
//	apptool <data-folder> ui|api [picker]
//
// It reads the launch token from the first line of stdin (a made-up test token, never
// a real one, and never a command argument), opens the store in <data-folder>, and
// serves on a random 127.0.0.1 port with the same server settings as `orchestra ui`
// (ReadHeaderTimeout, IdleTimeout, exclusive address on Windows). "ui" serves the
// embedded UI and the bootstrap exchange; "api" serves the API only. "picker" adds a
// native folder picker that answers with the fixed text "/picked/folder". Agents always
// fail to start: this tool only covers what needs no agent. GET /api/players reports
// fixed, made-up players and a one-model catalog (fixedPlayers).
//
// It prints "ready <port>", then "nonce <n>" lines with four one-use bootstrap nonces,
// and serves until stdin closes. Each further stdin line is a command, answered with
// one line:
//
//	publish <session-id> <json-object>
//	    journals the event and sends it to the session's subscribers (Manager.Publish,
//	    no player), prints "published <seq>" or "error <text>"
//	flood <session-id> <count> <bytes>
//	    publishes <count> events {"type":"text.delta","text":"xx..."} with <bytes>
//	    letters each, as fast as it can, prints "flooded <last-seq>" or "error <text>"
//
// When stdin closes it stops the server as `orchestra ui` does (Runtime.Stop), which
// closes event streams with TryAgainLater. Errors go to stderr with exit code 1; wrong
// arguments exit with 2.
package main

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"strconv"
	"strings"

	"github.com/Adeel0-0/agent-orchestra/internal/app"
	"github.com/Adeel0-0/agent-orchestra/internal/players"
	"github.com/Adeel0-0/agent-orchestra/internal/webui"
)

// nonces is how many bootstrap nonces the tool prints.
const nonces = 4

func main() {
	// An empty folder would make OpenStore use the user's real data folder.
	if len(os.Args) < 3 || len(os.Args) > 4 || os.Args[1] == "" ||
		(os.Args[2] != "ui" && os.Args[2] != "api") || (len(os.Args) == 4 && os.Args[3] != "picker") {
		fmt.Fprintln(os.Stderr, "usage: apptool <data-folder> ui|api [picker]")
		os.Exit(2)
	}
	if err := run(os.Args[1], os.Args[2] == "ui", len(os.Args) == 4); err != nil {
		fmt.Fprintln(os.Stderr, "error:", err)
		os.Exit(1)
	}
}

func run(data string, ui, picker bool) error {
	stdin := bufio.NewReader(os.Stdin)
	token, err := stdin.ReadString('\n')
	if err != nil {
		return fmt.Errorf("read token: %w", err)
	}
	cfg := app.Config{
		Token: strings.TrimRight(token, "\r\n"),
		Factory: func(app.Session, string) (players.Player, error) {
			return nil, errors.New("apptool starts no agents")
		},
		KeyPresent:   func() bool { return false },
		PlayerHealth: func(context.Context) []app.PlayerHealth { return fixedPlayers() },
		Models: func(context.Context) ([]any, error) {
			return []any{map[string]any{"id": "vendor/model<1>", "name": "Model & co", "context_length": 128000.0}}, nil
		},
	}
	if ui {
		cfg.Web = webui.FS()
	}
	if picker {
		cfg.FolderPicker = func(context.Context) (string, error) { return "/picked/folder", nil }
	}
	rt, err := app.StartRuntime(app.LaunchConfig{DataDir: data, App: cfg})
	if err != nil {
		return err
	}
	fmt.Printf("ready %d\n", rt.Port)
	for i := 0; i < nonces; i++ {
		fmt.Printf("nonce %s\n", rt.App.Bootstrap.Issue(60e9))
	}
	err = commands(stdin, rt.App)
	if stopErr := rt.Stop(); err == nil {
		err = stopErr
	}
	return err
}

// fixedPlayers is the made-up player health GET /api/players reports (the same in
// app_tool.rs): one ready player, one missing with a fix that needs HTML escaping, and
// OpenRouter logged out with the catalog.
func fixedPlayers() []app.PlayerHealth {
	path, version, fix, no := "C:/bin/codex", "codex 1.0", "Install <claude> & log in", false
	return []app.PlayerHealth{
		{ID: "codex", Name: "Codex", Path: &path, Version: &version},
		{ID: "claude", Name: "Claude", Fix: &fix},
		{ID: "openrouter", Name: "OpenRouter", LoggedIn: &no},
	}
}

// commands answers stdin commands until stdin closes.
func commands(stdin *bufio.Reader, a *app.App) error {
	for {
		line, err := stdin.ReadString('\n')
		if line = strings.TrimRight(line, "\r\n"); line != "" {
			fmt.Println(command(a, line))
		}
		if err == io.EOF {
			return nil
		}
		if err != nil {
			return err
		}
	}
}

func command(a *app.App, line string) string {
	name, rest, _ := strings.Cut(line, " ")
	switch name {
	case "publish":
		sid, raw, _ := strings.Cut(rest, " ")
		var event map[string]any
		if err := json.Unmarshal([]byte(raw), &event); err != nil || event == nil {
			return "error the event must be a JSON object"
		}
		rec, err := a.Manager.Publish(sid, event)
		if err != nil {
			return "error " + err.Error()
		}
		return fmt.Sprintf("published %d", rec.Seq)
	case "flood":
		fields := strings.Fields(rest)
		if len(fields) != 3 {
			return "error usage: flood <session-id> <count> <bytes>"
		}
		count, err1 := strconv.Atoi(fields[1])
		size, err2 := strconv.Atoi(fields[2])
		if err1 != nil || err2 != nil || count < 1 || size < 0 {
			return "error usage: flood <session-id> <count> <bytes>"
		}
		text := strings.Repeat("x", size)
		var last int64
		for i := 0; i < count; i++ {
			rec, err := a.Manager.Publish(fields[0], map[string]any{"type": "text.delta", "text": text})
			if err != nil {
				return "error " + err.Error()
			}
			last = rec.Seq
		}
		return fmt.Sprintf("flooded %d", last)
	}
	return "error unknown command"
}
