package main

import (
	"bufio"
	"context"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"regexp"
	"strconv"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/players"
)

// answer is one thing a program said or saved. Its name and type hold no text from the data;
// the text itself waits in a file.
type answer struct {
	name, kind string
	sum        [sha256.Size]byte
	at, length int64
	unsure     bool // a search that ran out of time
}

// answers are everything from one program in one round.
type answers struct {
	started      time.Time
	list         []answer
	file         *os.File
	out          *bufio.Writer
	size         int64
	ready, total time.Duration
}

func newAnswers(path string, started time.Time) (*answers, error) {
	f, err := os.OpenFile(path, os.O_RDWR|os.O_CREATE|os.O_EXCL, 0o600)
	if err != nil {
		return nil, err
	}
	return &answers{started: started, file: f, out: bufio.NewWriter(f)}, nil
}

func (a *answers) close() { a.file.Close() }

func (a *answers) add(name, text string) error {
	kind := typeOf(text)
	text = hideNow(text, a.started)
	a.list = append(a.list, answer{name: name, kind: kind, sum: sha256.Sum256([]byte(text)), at: a.size, length: int64(len(text))})
	n, err := a.out.WriteString(text)
	a.size += int64(n)
	return err
}

func (a *answers) text(one answer) ([]byte, error) {
	text := make([]byte, one.length)
	_, err := a.file.ReadAt(text, one.at)
	if errors.Is(err, io.EOF) && one.length == 0 {
		err = nil
	}
	return text, err
}

var (
	// Seconds since 1970 as both programs write them.
	moment = regexp.MustCompile(`\b1\d{9}(?:\.\d+)?\b|\b1\.\d+e\+0?9\b`)
	word   = regexp.MustCompile(`^[a-z_]{1,40}$`)
)

// known are the event types that may be shown.
var known = map[string]bool{
	"message.user": true, players.SessionStarted: true, players.TextDelta: true, players.ReasoningDelta: true,
	players.ToolStarted: true, players.ToolOutput: true, players.ToolFinished: true,
	players.PermissionRequested: true, "permission.answered": true, players.FileChanged: true,
	players.Notice: true, players.Error: true, players.TurnCompleted: true, "review.committed": true,
	"review.discarded": true, "review.merged": true, "review.pr": true, "verify.started": true, "verify.result": true,
}

// typeOf is an event's type in brackets, or nothing if it isn't a known one.
func typeOf(text string) string {
	var event struct {
		Type string `json:"type"`
	}
	if json.Unmarshal([]byte(text), &event) != nil || !known[event.Type] {
		return ""
	}
	return " (" + event.Type + ")"
}

// hideNow replaces times after started: both programs save when they were run.
func hideNow(text string, started time.Time) string {
	from := float64(started.Unix())
	return moment.ReplaceAllStringFunc(text, func(number string) string {
		if at, err := strconv.ParseFloat(number, 64); err == nil && at >= from {
			return "<now>"
		}
		return number
	})
}

// shown is how many differences are printed for one round; all are counted.
const shown = 40

// compare prints where the answers differ, without any of their text. It counts the differences
// and the searches that can't be compared, as one of them ran out of time.
func compare(ctx context.Context, ref, cand *answers, out io.Writer) (found, unsure int, err error) {
	if err := errors.Join(ref.out.Flush(), cand.out.Flush()); err != nil {
		return 0, 0, err
	}
	say := func(format string, args ...any) {
		if found++; found <= shown {
			fmt.Fprintf(out, "  "+format+"\n", args...)
		}
	}
	others := make(map[string]answer, len(cand.list))
	for _, a := range cand.list {
		if _, twice := others[a.name]; twice {
			return 0, 0, errors.New("two answers have the same name")
		}
		others[a.name] = a
	}
	for _, a := range ref.list {
		if err := ctx.Err(); err != nil {
			return 0, 0, err
		}
		b, ok := others[a.name]
		if !ok {
			say("%s: only Go has it", a.name)
			continue
		}
		delete(others, a.name)
		if a.unsure || b.unsure {
			unsure++
			continue
		}
		if a.sum == b.sum {
			continue
		}
		x, errX := ref.text(a)
		y, errY := cand.text(b)
		if err := errors.Join(errX, errY); err != nil {
			return 0, 0, err
		}
		at := 0
		for at < min(len(x), len(y)) && x[at] == y[at] {
			at++
		}
		say("%s%s: first difference at byte %d (Go %d bytes, Rust %d)", a.name, a.kind, at, len(x), len(y))
	}
	for _, b := range cand.list {
		if _, left := others[b.name]; left {
			say("%s: only Rust has it", b.name)
		}
	}
	if found > shown {
		fmt.Fprintf(out, "  ... and %d more\n", found-shown)
	}
	if found == 0 {
		fmt.Fprintf(out, "  %d answers and saved items are the same.\n", len(ref.list)-unsure)
	}
	return found, unsure, nil
}
