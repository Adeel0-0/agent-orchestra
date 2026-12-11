// Command tooltool runs the file and shell tools that API models use with the real
// Go code (internal/tools), so the comparison suite can run it next to the matching
// Rust program (see tools_test.go). It is a test tool: it is never built into a
// release.
//
//	tooltool files <root>   reads one JSON call per stdin line, {"tool": ..., "args": {...}},
//	                        and prints one JSON line per call: {"ok", "output", "path",
//	                        "kind"} or {"error"}. A root that can't be used prints
//	                        {"error"} once.
//	tooltool shell <root>   reads {"command": ..., "timeout": <any, optional>,
//	                        "cancel": "start"|"output"|"", "limit": <n>} per line and
//	                        prints {"ok", "output", "live"} or {"error", "canceled",
//	                        "unconfirmed"}. "live" joins the text sent while it ran.
//	tooltool policy         reads {"mode": ..., "tool": ...} per line, prints {"ask"} or
//	                        {"error"}
//	tooltool schemas        prints the tool schemas as JSON
//
// Helper modes, run as commands by the shell scenarios. They use only the standard
// library, so any build of this tool can be the helper:
//
//	tooltool print <n>          prints n "x" and a new line
//	tooltool bytes <hex>...     writes each hex string's bytes, 100 ms apart
//	tooltool env <name>...      prints {"<name>": value or null} as JSON
//	tooltool exit <code>        exits with code
//	tooltool sleep <seconds>    sleeps
//	tooltool launch <marker>    starts "grandchild <marker>" sharing its output, waits
//	                            until it has started, prints "launched" and exits
//	tooltool grandchild <marker> creates <marker>.started, waits 2 seconds, creates <marker>
//
// Wrong arguments exit with 2, and other failures with 1.
package main

import (
	"bufio"
	"context"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"strconv"
	"strings"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/proctree"
	"github.com/Adeel0-0/agent-orchestra/internal/tools"
)

const (
	grandchildDelay = 2 * time.Second
	startedLimit    = 10 * time.Second
)

func main() {
	if len(os.Args) < 2 {
		usage()
	}
	args := os.Args[2:]
	var err error
	switch os.Args[1] {
	case "files":
		need(args, 1)
		err = files(args[0])
	case "shell":
		need(args, 1)
		err = shell(args[0])
	case "policy":
		need(args, 0)
		err = policy()
	case "schemas":
		need(args, 0)
		err = json.NewEncoder(os.Stdout).Encode(tools.Schemas())
	case "print":
		need(args, 1)
		n, convErr := strconv.Atoi(args[0])
		if convErr != nil {
			usage()
		}
		fmt.Print(strings.Repeat("x", n) + "\n")
	case "bytes":
		for i, h := range args {
			b, decErr := hex.DecodeString(h)
			if decErr != nil {
				usage()
			}
			if i > 0 {
				time.Sleep(100 * time.Millisecond)
			}
			if _, err = os.Stdout.Write(b); err != nil {
				break
			}
		}
	case "env":
		out := map[string]any{}
		for _, k := range args {
			if v, ok := os.LookupEnv(k); ok {
				out[k] = v
			} else {
				out[k] = nil
			}
		}
		err = json.NewEncoder(os.Stdout).Encode(out)
	case "exit":
		need(args, 1)
		code, convErr := strconv.Atoi(args[0])
		if convErr != nil {
			usage()
		}
		os.Exit(code)
	case "sleep":
		need(args, 1)
		s, convErr := strconv.ParseFloat(args[0], 64)
		if convErr != nil {
			usage()
		}
		time.Sleep(time.Duration(s * float64(time.Second)))
	case "launch":
		need(args, 1)
		err = launch(args[0])
	case "grandchild":
		need(args, 1)
		if err = os.WriteFile(args[0]+".started", nil, 0o644); err == nil {
			time.Sleep(grandchildDelay)
			err = os.WriteFile(args[0], nil, 0o644)
		}
	default:
		usage()
	}
	if err != nil {
		fmt.Fprintln(os.Stderr, "error:", err)
		os.Exit(1)
	}
}

func usage() {
	fmt.Fprintln(os.Stderr, "usage: tooltool files|shell|policy|schemas|print|bytes|env|exit|sleep|launch|grandchild ...")
	os.Exit(2)
}

func need(args []string, n int) {
	if len(args) != n {
		usage()
	}
}

// lines calls f with each stdin line decoded like tool arguments (numbers stay
// json.Number), and prints what it returns as one JSON line.
func lines(f func(map[string]any) map[string]any) error {
	in := bufio.NewScanner(os.Stdin)
	in.Buffer(make([]byte, 0, 1<<20), 8<<20)
	out := json.NewEncoder(os.Stdout)
	for in.Scan() {
		dec := json.NewDecoder(strings.NewReader(in.Text()))
		dec.UseNumber()
		var call map[string]any
		if err := dec.Decode(&call); err != nil {
			return err
		}
		if err := out.Encode(f(call)); err != nil {
			return err
		}
	}
	return in.Err()
}

func files(root string) error {
	ft, err := tools.NewFileTools(root, 0)
	if err != nil {
		return json.NewEncoder(os.Stdout).Encode(map[string]any{"error": err.Error()})
	}
	return lines(func(call map[string]any) map[string]any {
		name, _ := call["tool"].(string)
		args, _ := call["args"].(map[string]any)
		if limit, ok := call["scan_limit"].(json.Number); ok {
			n, _ := limit.Int64()
			ft.ScanLimit = int(n)
		} else {
			ft.ScanLimit = tools.DefaultScanLimit
		}
		r, err := ft.Execute(name, args)
		if err != nil {
			return map[string]any{"error": err.Error()}
		}
		return map[string]any{"ok": r.OK, "output": r.Output, "path": r.Path, "kind": r.Kind}
	})
}

func shell(root string) error {
	sh := tools.NewShell(root)
	return lines(func(call map[string]any) map[string]any {
		command, _ := call["command"].(string)
		mode, _ := call["cancel"].(string)
		sh.OutputLimit = 0
		if limit, ok := call["limit"].(json.Number); ok {
			n, _ := limit.Int64()
			sh.OutputLimit = int(n)
		}
		ctx, cancel := context.WithCancel(context.Background())
		defer cancel()
		if mode == "start" {
			cancel()
		}
		var live strings.Builder
		r, err := sh.Run(ctx, command, call["timeout"], func(chunk string) {
			live.WriteString(chunk)
			if mode == "output" {
				cancel()
			}
		})
		if err != nil {
			return map[string]any{"error": err.Error(), "canceled": errors.Is(err, context.Canceled),
				"unconfirmed": errors.Is(err, proctree.ErrUnconfirmed)}
		}
		return map[string]any{"ok": r.OK, "output": r.Output, "live": live.String()}
	})
}

func policy() error {
	return lines(func(call map[string]any) map[string]any {
		mode, _ := call["mode"].(string)
		tool, _ := call["tool"].(string)
		ask, err := tools.NeedsPermission(mode, tool)
		if err != nil {
			return map[string]any{"error": err.Error()}
		}
		return map[string]any{"ask": ask}
	})
}

// launch starts a grandchild that keeps this process's output open, then exits.
func launch(marker string) error {
	self, err := os.Executable()
	if err != nil {
		return err
	}
	cmd := exec.Command(self, "grandchild", marker)
	cmd.Stdout, cmd.Stderr = os.Stdout, os.Stderr
	if err := cmd.Start(); err != nil {
		return err
	}
	deadline := time.Now().Add(startedLimit)
	for {
		if _, err := os.Stat(marker + ".started"); err == nil {
			break
		}
		if time.Now().After(deadline) {
			return errors.New("the grandchild did not start")
		}
		time.Sleep(10 * time.Millisecond)
	}
	fmt.Println("launched")
	return cmd.Process.Release()
}
