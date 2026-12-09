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
// fail to start: this tool only covers what needs no agent.
//
// It prints "ready <port>", then "nonce <n>" lines with four one-use bootstrap nonces,
// and serves until stdin closes. Errors go to stderr with exit code 1; wrong arguments
// exit with 2.
package main

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"io"
	"os"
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
		KeyPresent: func() bool { return false },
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
	_, err = io.Copy(io.Discard, stdin)
	if stopErr := rt.Stop(); err == nil {
		err = stopErr
	}
	return err
}
