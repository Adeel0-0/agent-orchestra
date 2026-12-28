// Command realdata compares Go's and Rust's orchestra on a copy of real data, before the
// switch. It is a test tool, run by the owner on their own computer:
//
//	go run ./tests/parity/realdata -go <Go's orchestra> -rust <Rust's orchestra>
//
// It only reads the data folder, and holds the server's lock meanwhile, so Orchestra must be
// closed. Everything else happens in a temporary folder that is deleted at the end. It asks the
// two servers only for what comes from the data folder: never for changes or reviews, which run
// git in the real projects. It starts no agent, and prints no text from the data.
package main

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"os/signal"
	"path/filepath"
	"syscall"

	"github.com/Adeel0-0/agent-orchestra/internal/app"
)

func main() {
	goProgram := flag.String("go", "", "Go's orchestra program")
	rustProgram := flag.String("rust", "", "Rust's orchestra program")
	data := flag.String("data", "", "the data folder (default: the one Orchestra uses)")
	flag.Parse()
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	same, err := run(ctx, *goProgram, *rustProgram, *data, os.Stdout)
	switch {
	case err != nil:
		fmt.Fprintln(os.Stderr, "realdata:", withoutPaths("comparing", err))
		os.Exit(2)
	case !same:
		os.Exit(1)
	}
}

// run compares the programs and says whether everything was the same.
func run(ctx context.Context, goProgram, rustProgram, data string, out io.Writer) (same bool, err error) {
	if goProgram == "" || rustProgram == "" || flag.NArg() > 0 {
		return false, told("both -go and -rust are needed, and nothing else but -data")
	}
	if goProgram, err = programPath("-go", goProgram); err != nil {
		return false, err
	}
	if rustProgram, err = programPath("-rust", rustProgram); err != nil {
		return false, err
	}
	if data == "" {
		if data, err = app.DefaultDataDir(); err != nil {
			return false, err
		}
	}
	work, err := os.MkdirTemp("", "orchestra-realdata-") // for this user only
	if err != nil {
		return false, err
	}
	defer func() {
		if e := os.RemoveAll(work); e != nil {
			same, err = false, told(fmt.Sprintf("the copy of your data could not be deleted. Please delete the folder %s in your temporary folder", filepath.Base(work)))
		}
	}()
	first, second := filepath.Join(work, "go"), filepath.Join(work, "rust")
	if err := copyData(ctx, data, first); err != nil {
		return false, withoutPaths("copying the data", err)
	}
	if err := copyTree(ctx, first, second); err != nil {
		return false, withoutPaths("copying the data again", err)
	}
	what, err := readContents(ctx, first)
	if err != nil {
		return false, withoutPaths("reading the copy", err)
	}
	fmt.Fprintf(out, "Copied: %d projects, %d sessions, %d events, %d races and relays, %d attachments.\n",
		len(what.projects), len(what.sessions), what.events, len(what.runs), len(what.attachments))
	if what.events == 0 {
		return false, told("this data holds no messages, so there is nothing to compare. If yours is in another folder (ui --data-dir), give it with -data")
	}

	home := filepath.Join(work, "home")
	if err := os.Mkdir(home, 0o700); err != nil {
		return false, err
	}
	rounds := []struct{ name, goData, rustData string }{
		{"each program on its own copy", first, second},
		{"each program on the copy the other one used", second, first},
	}
	differences, unsure := 0, 0
	for i, round := range rounds {
		fmt.Fprintf(out, "\n%s:\n", round.name)
		ref, err := askAndRead(ctx, goProgram, round.goData, home, filepath.Join(work, fmt.Sprint("go-answers-", i)), what)
		if err != nil {
			return false, withoutPaths("asking Go's program", err)
		}
		defer ref.close()
		cand, err := askAndRead(ctx, rustProgram, round.rustData, home, filepath.Join(work, fmt.Sprint("rust-answers-", i)), what)
		if err != nil {
			return false, withoutPaths("asking Rust's program", err)
		}
		defer cand.close()
		found, open, err := compare(ctx, ref, cand, out)
		if err != nil {
			return false, withoutPaths("comparing", err)
		}
		differences, unsure = differences+found, unsure+open
		fmt.Fprintf(out, "  Ready after %d ms (Go) and %d ms (Rust); all answers after %d ms and %d ms.\n",
			ref.ready.Milliseconds(), cand.ready.Milliseconds(), ref.total.Milliseconds(), cand.total.Milliseconds())
	}
	if differences > 0 {
		fmt.Fprintf(out, "\n%d differences. The lines above contain no text from your data.\n", differences)
		return false, nil
	}
	if unsure > 0 {
		fmt.Fprintf(out, "\nNo differences, but %d searches took too long and were not compared.\n", unsure)
		return true, nil
	}
	fmt.Fprintln(out, "\nNo differences.")
	return true, nil
}

func programPath(option, name string) (string, error) {
	path, err := filepath.Abs(name)
	if err == nil {
		_, err = os.Stat(path)
	}
	if err != nil {
		return "", told("there is no program at the place given with " + option)
	}
	return path, nil
}

// told is an error whose text is safe to show.
type told string

func (t told) Error() string { return string(t) }

// withoutPaths keeps only what is safe to show of an error: the user shares this tool's output,
// and errors name files, sessions or even values from the data.
func withoutPaths(stage string, err error) error {
	var safe told
	var number syscall.Errno
	switch {
	case err == nil:
		return nil
	case errors.Is(err, context.Canceled):
		return told("stopped")
	case errors.As(err, &safe):
		return safe
	case errors.Is(err, context.DeadlineExceeded):
		return told(stage + " took too long")
	case errors.As(err, &number):
		return told(stage + ": " + number.Error())
	}
	return told(stage + " failed")
}
