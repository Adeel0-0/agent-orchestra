// Command proctool finds, starts and stops programs with the real Go code, so the
// comparison suite can run it next to a matching Rust program (see procs_test.go). It
// is a test tool: it is never built into a release.
//
//	proctool resolve <name>                       prints "found <path>" or "none"
//	                                              (runner.Resolve, with this process's
//	                                              PATH, PATHEXT and current folder)
//	proctool start <program> [args...]            starts the program the way an agent
//	                                              is started, waits for it and stops
//	                                              its group; prints "ok" or "error: ..."
//	proctool tree kill|leftover <helper> <marker> starts "<helper> child <marker> ...",
//	                                              waits for "ready", then stops the
//	                                              group; prints "stopped" or "error: ...",
//	                                              then waits for stdin to close
//
// Helper modes, used as the tree that "tree" stops. They use only the standard
// library, so any build of this tool can be the helper:
//
//	proctool child <marker> stay|exit   starts a grandchild, waits until it has
//	                                    started, prints "ready", then sleeps for a
//	                                    minute (stay) or exits (exit)
//	proctool grandchild <marker>        creates <marker>.started, waits 2 seconds,
//	                                    then creates <marker>
//	proctool noop [args...]             exits 0
//
// Wrong arguments exit with 2, and other failures with 1.
package main

import (
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/runner"
)

const (
	grandchildDelay = 2 * time.Second
	startedLimit    = 10 * time.Second
	stayFor         = time.Minute
)

func main() {
	if len(os.Args) < 2 {
		usage()
	}
	args := os.Args[2:]
	var err error
	switch os.Args[1] {
	case "resolve":
		need(args, 1)
		if path := runner.Resolve(args[0]); path != "" {
			fmt.Println("found", path)
		} else {
			fmt.Println("none")
		}
	case "start":
		if len(args) < 1 {
			usage()
		}
		report(start(args), "ok")
	case "tree":
		need(args, 3)
		if args[0] != "kill" && args[0] != "leftover" {
			usage()
		}
		report(tree(args[0], args[1], args[2]), "stopped")
		// Go has already closed the group; wait like the Rust tool, which keeps it.
		_, _ = io.Copy(io.Discard, os.Stdin)
	case "child":
		need(args, 2)
		err = child(args[0], args[1])
	case "grandchild":
		need(args, 1)
		err = grandchild(args[0])
	case "noop":
	default:
		usage()
	}
	if err != nil {
		fmt.Fprintln(os.Stderr, "error:", err)
		os.Exit(1)
	}
}

func usage() {
	fmt.Fprintln(os.Stderr, "usage: proctool resolve|start|tree|child|grandchild|noop ...")
	os.Exit(2)
}

func need(args []string, n int) {
	if len(args) != n {
		usage()
	}
}

// report prints ok, or the error on stdout so that the suite can compare its text.
func report(err error, ok string) {
	if err != nil {
		fmt.Println("error:", err)
		return
	}
	fmt.Println(ok)
}

// start runs argv like an agent with no stdin, then stops its group.
func start(argv []string) error {
	p, err := runner.StartStream(argv, runner.StreamOptions{})
	if err != nil {
		return err
	}
	p.Wait()
	return p.Kill()
}

// tree starts the helper's child and stops its group. "kill" stops it while the
// child still runs; "leftover" waits for the child to exit first, leaving only the
// grandchild running.
func tree(mode, helper, marker string) error {
	stay := "stay"
	if mode == "leftover" {
		stay = "exit"
	}
	p, err := runner.StartStream([]string{helper, "child", marker, stay}, runner.StreamOptions{})
	if err != nil {
		return err
	}
	ready := false
	if err := p.Lines(func(line string) bool {
		ready = line == "ready"
		return false
	}); err != nil {
		return errors.Join(err, p.Kill())
	}
	if !ready {
		return errors.Join(errors.New("the child did not print ready"), p.Kill())
	}
	if mode == "leftover" {
		p.Wait()
	}
	return p.Kill()
}

func child(marker, then string) error {
	if then != "stay" && then != "exit" {
		usage()
	}
	self, err := os.Executable()
	if err != nil {
		return err
	}
	// No stdio: the grandchild must not keep its parent's output open.
	cmd := exec.Command(self, "grandchild", marker)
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
	fmt.Println("ready")
	if then == "stay" {
		time.Sleep(stayFor)
	}
	return cmd.Process.Release()
}

func grandchild(marker string) error {
	if err := os.WriteFile(marker+".started", nil, 0o644); err != nil {
		return err
	}
	time.Sleep(grandchildDelay)
	return os.WriteFile(marker, nil, 0o644)
}
