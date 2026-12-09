// Command lockholder takes one of Orchestra's three OS locks with the real Go code and
// holds it until its stdin closes. The comparison suite starts one of these and a
// matching Rust program, to prove that the two languages exclude each other. It is a
// test tool: it is never built into a release.
//
//	lockholder guard <orchestra-folder>  prints "waiting", waits for writer.lock.guard,
//	                                     then prints "locked"
//	lockholder server <data-folder>      prints "locked", or "owned" if another server
//	                                     holds server.lock (then it exits at once)
//	lockholder daemon <orchestra-folder> prints "locked", or "running" if another daemon
//	                                     holds daemon.lock (then it exits at once)
//
// After printing "locked" it keeps the lock until stdin closes, then releases it and
// exits 0. Errors go to stderr with exit code 1, and wrong arguments, including an
// empty folder, exit with 2.
package main

import (
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"

	"github.com/Adeel0-0/agent-orchestra/internal/app"
	"github.com/Adeel0-0/agent-orchestra/internal/bus"
)

func main() {
	// An empty folder would make OpenStore use the user's real data folder.
	if len(os.Args) != 3 || os.Args[2] == "" {
		fmt.Fprintln(os.Stderr, "usage: lockholder guard|server|daemon <folder>")
		os.Exit(2)
	}
	if err := run(os.Args[1], os.Args[2]); err != nil {
		fmt.Fprintln(os.Stderr, "error:", err)
		os.Exit(1)
	}
}

func run(kind, folder string) error {
	switch kind {
	case "guard":
		locks, err := bus.NewLockManager(folder)
		if err != nil {
			return err
		}
		fmt.Println("waiting")
		return locks.WithGuard(holdUntilStdinCloses)
	case "server":
		store, err := app.OpenStore(folder, app.StoreOptions{})
		if errors.Is(err, app.ErrServerOwned) {
			fmt.Println("owned")
			return nil
		}
		if err != nil {
			return err
		}
		defer store.Close()
		return holdUntilStdinCloses()
	case "daemon":
		// A copy of lockDaemon in internal/daemon/daemon.go (unexported): daemon.New
		// has made the folder; open, then bus.TryLockFile. Keep the two in step.
		if err := os.MkdirAll(folder, 0o755); err != nil {
			return err
		}
		f, err := os.OpenFile(filepath.Join(folder, "daemon.lock"), os.O_RDWR|os.O_CREATE, 0o644)
		if err != nil {
			return err
		}
		defer f.Close()
		if err := bus.TryLockFile(f); errors.Is(err, bus.ErrFileLocked) {
			fmt.Println("running")
			return nil
		} else if err != nil {
			return err
		}
		return holdUntilStdinCloses()
	}
	return fmt.Errorf("unknown lock %q", kind)
}

func holdUntilStdinCloses() error {
	fmt.Println("locked")
	_, err := io.Copy(io.Discard, os.Stdin)
	return err
}
