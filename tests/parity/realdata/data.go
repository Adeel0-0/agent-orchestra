package main

import (
	"context"
	"database/sql"
	"errors"
	"io"
	"io/fs"
	"net/url"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"time"
	"unicode"

	_ "modernc.org/sqlite"

	"github.com/Adeel0-0/agent-orchestra/internal/bus"
)

const database = "orchestra.db"

// copied are the parts of the data folder that are compared. Worktrees stay out: they can be
// large, and are copies of the user's projects.
var copied = []string{database, database + "-wal", "sessions", "attachments"}

// copyData copies the data folder while it holds the server's lock, so no Orchestra writes there.
func copyData(ctx context.Context, from, to string) error {
	if _, err := os.Lstat(filepath.Join(from, database)); err != nil {
		return told("there is no Orchestra data in that folder")
	}
	lock, err := os.Open(filepath.Join(from, "server.lock")) // only to read
	switch {
	case errors.Is(err, fs.ErrNotExist): // no server ever used it
	case err != nil:
		return err
	default:
		defer lock.Close()
		if err := bus.TryLockFile(lock); errors.Is(err, bus.ErrFileLocked) {
			return told("Orchestra is running with this data. Close it first, then try again")
		} else if err != nil {
			return err
		}
	}
	if err := os.Mkdir(to, 0o700); err != nil {
		return err
	}
	for _, name := range copied {
		if _, err := os.Lstat(filepath.Join(from, name)); errors.Is(err, fs.ErrNotExist) {
			continue
		}
		if err := copyTree(ctx, filepath.Join(from, name), filepath.Join(to, name)); err != nil {
			return err
		}
	}
	return nil
}

// copyTree copies files and folders. It refuses links (and Windows junctions): nothing outside
// is read, and nothing is left out in silence.
func copyTree(ctx context.Context, from, to string) error {
	return filepath.WalkDir(from, func(path string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		rel, err := filepath.Rel(from, path)
		if err != nil {
			return err
		}
		target := filepath.Join(to, rel)
		switch {
		case d.IsDir():
			return os.MkdirAll(target, 0o700)
		case d.Type().IsRegular():
			return copyFile(ctx, path, target)
		}
		return told("the data folder holds a link or a special file, so it can't be compared")
	})
}

func copyFile(ctx context.Context, from, to string) (err error) {
	in, err := os.Open(from)
	if err != nil {
		return err
	}
	defer in.Close()
	out, err := os.OpenFile(to, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o600)
	if err != nil {
		return err
	}
	defer func() { err = errors.Join(err, out.Close()) }()
	_, err = io.Copy(out, stoppable{ctx, in})
	return err
}

// stoppable ends reading when ctx does.
type stoppable struct {
	ctx context.Context
	in  io.Reader
}

func (s stoppable) Read(p []byte) (int, error) {
	if err := s.ctx.Err(); err != nil {
		return 0, err
	}
	return s.in.Read(p)
}

type session struct {
	id, project string
	last        int64 // its last event
}

type attachment struct{ session, name string }

// contents says what to ask for. Its texts are never printed.
type contents struct {
	projects, runs []string
	sessions       []session
	events         int
	words          []string // to search for
	attachments    []attachment
	started        time.Time // times from now on differ between the programs
}

func readContents(ctx context.Context, data string) (what contents, err error) {
	what.started = time.Now()
	db, err := openDatabase(data)
	if err != nil {
		return what, err
	}
	defer func() { err = errors.Join(err, db.Close()) }()
	at, next := 0, 0
	err = errors.Join(
		rows(ctx, db, "SELECT id FROM projects ORDER BY id", func(r *sql.Rows) error {
			var id string
			err := r.Scan(&id)
			what.projects = append(what.projects, id)
			return err
		}),
		rows(ctx, db, `SELECT id,project_id,(SELECT COALESCE(MAX(seq),0) FROM events WHERE session_id=sessions.id),
			(SELECT COUNT(*) FROM events WHERE session_id=sessions.id) FROM sessions ORDER BY id`, func(r *sql.Rows) error {
			var s session
			var n int
			err := r.Scan(&s.id, &s.project, &s.last, &n)
			what.sessions = append(what.sessions, s)
			what.events += n
			return err
		}),
		rows(ctx, db, "SELECT COALESCE(json_extract(payload,'$.text'),'') FROM events ORDER BY session_id,seq", func(r *sql.Rows) error {
			var text string
			err := r.Scan(&text)
			if at++; at >= next && what.addWord(text) {
				next = at + what.events/words
			}
			return err
		}),
	)
	if err != nil {
		return what, err
	}
	var tables int
	if err := db.QueryRow("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='runs'").Scan(&tables); err != nil {
		return what, err
	}
	if tables == 1 {
		err = rows(ctx, db, "SELECT id FROM runs ORDER BY id", func(r *sql.Rows) error {
			var id string
			err := r.Scan(&id)
			what.runs = append(what.runs, id)
			return err
		})
	}
	return what, errors.Join(err, what.findAttachments(filepath.Join(data, "attachments")))
}

// words is how many different words are searched for, spread over the data.
const words = 20

// addWord keeps one new word of a text, if it has one of a usual length.
func (c *contents) addWord(text string) bool {
	if len(c.words) == words {
		return false
	}
	for _, word := range strings.FieldsFunc(text, func(r rune) bool { return !unicode.IsLetter(r) }) {
		if len(word) >= 5 && len(word) <= 40 && !slices.Contains(c.words, word) {
			c.words = append(c.words, word)
			return true
		}
	}
	return false
}

func (c *contents) findAttachments(root string) error {
	folders, err := os.ReadDir(root)
	if errors.Is(err, fs.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	for _, folder := range folders {
		if !folder.IsDir() {
			continue // such as desktop.ini
		}
		files, err := os.ReadDir(filepath.Join(root, folder.Name()))
		if err != nil {
			return err
		}
		for _, file := range files {
			c.attachments = append(c.attachments, attachment{folder.Name(), file.Name()})
		}
	}
	return nil
}

func openDatabase(data string) (*sql.DB, error) {
	path := filepath.ToSlash(filepath.Join(data, database))
	if !strings.HasPrefix(path, "/") {
		path = "/" + path // file:///C:/...
	}
	return sql.Open("sqlite", (&url.URL{Scheme: "file", Path: path}).String())
}

func rows(ctx context.Context, db *sql.DB, query string, each func(*sql.Rows) error) (err error) {
	r, err := db.QueryContext(ctx, query)
	if err != nil {
		return err
	}
	defer func() { err = errors.Join(err, r.Close()) }()
	for r.Next() {
		if err := each(r); err != nil {
			return err
		}
	}
	return r.Err()
}
