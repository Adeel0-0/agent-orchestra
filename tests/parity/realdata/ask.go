package main

import (
	"bufio"
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"net/http"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"time"

	"github.com/coder/websocket"
)

const (
	startLimit  = 2 * time.Minute // opening a large folder repairs transcripts
	answerLimit = time.Minute
	largestBody = 256 << 20
)

// server is a running `orchestra serve`. Its token is never printed.
type server struct {
	cmd                *exec.Cmd
	origin, authorized string
	untie              func()
}

// askAndRead asks a program for everything, and then reads what it left in its data folder.
func askAndRead(ctx context.Context, program, data, home, file string, what contents) (*answers, error) {
	got, err := newAnswers(file, what.started)
	if err != nil {
		return nil, err
	}
	if err = ask(ctx, program, data, home, what, got); err == nil {
		err = got.addSaved(ctx, data)
	}
	if err != nil {
		got.close()
		return nil, err
	}
	return got, nil
}

// ask starts program on data, asks for everything in what, and ends it.
func ask(ctx context.Context, program, data, home string, what contents, got *answers) (err error) {
	began := time.Now()
	s, err := start(ctx, program, data, home)
	if err != nil {
		return err
	}
	defer func() {
		ended := s.stop()
		if err == nil {
			err = got.add("how the server ended", ended)
		}
	}()
	get := func(name, path string) {
		if err != nil {
			return
		}
		text, e := s.get(ctx, path)
		if err = e; err == nil {
			err = got.add(name, text)
		}
	}
	get("projects", "/api/projects")
	got.ready = time.Since(began)
	for i, id := range what.projects {
		at := "/api/projects/" + url.PathEscape(id)
		get(fmt.Sprintf("sessions of project %d", i+1), at+"/sessions")
		get(fmt.Sprintf("races and relays of project %d", i+1), at+"/runs")
		for w, word := range what.words {
			get(fmt.Sprintf("search %d in project %d", w+1, i+1), at+"/search?q="+url.QueryEscape(word))
			if err == nil {
				last := &got.list[len(got.list)-1]
				last.unsure, err = got.partial(*last)
			}
		}
	}
	for i, id := range what.runs {
		get(fmt.Sprintf("race or relay %d", i+1), "/api/runs/"+url.PathEscape(id))
	}
	for i, file := range what.attachments {
		get(fmt.Sprintf("attachment %d", i+1), "/api/sessions/"+url.PathEscape(file.session)+"/attachments/"+url.PathEscape(file.name))
	}
	for i, one := range what.sessions {
		if err == nil {
			err = s.events(ctx, fmt.Sprintf("session %d", i+1), one, got)
		}
	}
	got.total = time.Since(began)
	return err
}

// partial says whether a search gave up before it had seen everything.
func (a *answers) partial(search answer) (bool, error) {
	if err := a.out.Flush(); err != nil {
		return false, err
	}
	text, err := a.text(search)
	return bytes.Contains(text, []byte(`"partial": true`)) || bytes.Contains(text, []byte(`"partial":true`)), err
}

// environment is what the servers get: nothing of the user's own, such as keys.
func environment(home string) []string {
	env := []string{"HOME=" + home, "USERPROFILE=" + home, "APPDATA=" + home, "LOCALAPPDATA=" + home}
	for _, name := range []string{"PATH", "SystemRoot", "SystemDrive", "windir", "ComSpec", "PATHEXT", "TEMP", "TMP", "TMPDIR", "LANG"} {
		if value, ok := os.LookupEnv(name); ok {
			env = append(env, name+"="+value)
		}
	}
	return env
}

func start(ctx context.Context, program, data, home string) (*server, error) {
	cmd := exec.CommandContext(ctx, program, "serve", "--data-dir", data)
	cmd.Dir = home
	cmd.Env = environment(home)
	cmd.WaitDelay = time.Second
	out, err := cmd.StdoutPipe()
	if err != nil {
		return nil, err
	}
	if err := cmd.Start(); err != nil {
		return nil, err
	}
	untie, err := tie(cmd)
	if err != nil {
		cmd.Process.Kill()
		cmd.Wait()
		return nil, err
	}
	s := &server{cmd: cmd, untie: untie}
	late := time.AfterFunc(startLimit, func() { cmd.Process.Kill() })
	defer late.Stop()
	lines := bufio.NewScanner(out)
	for lines.Scan() {
		if v, ok := strings.CutPrefix(lines.Text(), "Orchestra API: "); ok {
			s.origin = strings.TrimSpace(v)
		} else if v, ok := strings.CutPrefix(lines.Text(), "Authorization: "); ok {
			s.authorized = strings.TrimSpace(v)
			go io.Copy(io.Discard, out)
			return s, nil
		}
	}
	s.stop()
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	return nil, told("the server did not start")
}

// stop ends the server and says how it ended. Windows can't send Ctrl+C to one program, so there
// it is killed; SQLite copes with that.
func (s *server) stop() string {
	defer s.untie()
	if runtime.GOOS == "windows" || s.cmd.Process.Signal(os.Interrupt) != nil {
		s.cmd.Process.Kill()
	}
	late := time.AfterFunc(20*time.Second, func() { s.cmd.Process.Kill() })
	defer late.Stop()
	s.cmd.Wait()
	return s.cmd.ProcessState.String()
}

func (s *server) get(ctx context.Context, path string) (string, error) {
	ctx, cancel := context.WithTimeout(ctx, answerLimit)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, s.origin+path, nil)
	if err != nil {
		return "", told("an address could not be used")
	}
	req.Header.Set("Authorization", s.authorized)
	client := http.Client{Transport: &http.Transport{Proxy: nil}}
	defer client.CloseIdleConnections()
	res, err := client.Do(req)
	if err != nil {
		return "", err
	}
	defer res.Body.Close()
	body, err := io.ReadAll(io.LimitReader(res.Body, largestBody+1))
	if len(body) > largestBody {
		return "", told("an answer is too large to compare")
	}
	return fmt.Sprintf("%d %s\n%s", res.StatusCode, res.Header.Get("Content-Type"), body), err
}

// events reads a session's whole journal over the WebSocket, as the page does.
func (s *server) events(ctx context.Context, name string, one session, got *answers) error {
	if one.last == 0 {
		return nil
	}
	ctx, cancel := context.WithTimeout(ctx, 5*answerLimit)
	defer cancel()
	token := strings.TrimPrefix(s.authorized, "Bearer ")
	conn, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(s.origin, "http")+"/api/sessions/"+url.PathEscape(one.id)+"/events?after=0",
		&websocket.DialOptions{Subprotocols: []string{"orchestra", "orchestra.token." + token},
			HTTPClient: &http.Client{Transport: &http.Transport{Proxy: nil}}})
	if err != nil {
		return errors.Join(ctx.Err(), told(name+": its events can't be read"))
	}
	defer conn.CloseNow()
	conn.SetReadLimit(largestBody)
	for n := 1; ; n++ {
		_, data, err := conn.Read(ctx)
		if err != nil {
			return errors.Join(ctx.Err(), told(fmt.Sprintf("%s: its events ended after %d", name, n-1)))
		}
		if err := got.add(fmt.Sprintf("event %d of %s", n, name), string(data)); err != nil {
			return err
		}
		var event struct {
			Seq int64 `json:"seq"`
		}
		// The servers may have added an event to an interrupted turn: that is saved data, and
		// compared there.
		if json.Unmarshal(data, &event) != nil || event.Seq >= one.last {
			return nil
		}
	}
}

// addSaved adds what a program left in its data folder: the tables with every row, and the files.
func (a *answers) addSaved(ctx context.Context, data string) (err error) {
	db, err := openDatabase(data)
	if err != nil {
		return err
	}
	defer func() { err = errors.Join(err, db.Close()) }()
	var tables, shape []string
	err = rows(ctx, db, "SELECT type,name,COALESCE(sql,'') FROM sqlite_master ORDER BY type,name", func(r *sql.Rows) error {
		var kind, name, sql string
		err := r.Scan(&kind, &name, &sql)
		if shape = append(shape, kind+" "+name+" "+sql); kind == "table" {
			tables = append(tables, name)
		}
		return err
	})
	if err == nil {
		err = a.add("the database's tables", strings.Join(shape, "\n"))
	}
	if err != nil {
		return err
	}
	for t, table := range tables {
		saved, err := tableRows(ctx, db, table)
		if err != nil {
			return err
		}
		shown := fmt.Sprintf("table %d", t+1)
		if word.MatchString(table) { // the programs' own tables
			shown = "table " + table
		}
		for i, row := range saved {
			if err := a.add(fmt.Sprintf("saved row %d of %s", i+1, shown), row); err != nil {
				return err
			}
		}
	}
	return errors.Join(a.addFiles(ctx, data, "sessions", "transcript"), a.addFiles(ctx, data, "attachments", "attachment file"))
}

func tableRows(ctx context.Context, db *sql.DB, table string) (saved []string, err error) {
	err = rows(ctx, db, `SELECT * FROM "`+strings.ReplaceAll(table, `"`, `""`)+`"`, func(r *sql.Rows) error {
		columns, err := r.Columns()
		if err != nil {
			return err
		}
		values, into := make([]any, len(columns)), make([]any, len(columns))
		for i := range values {
			into[i] = &values[i]
		}
		if err := r.Scan(into...); err != nil {
			return err
		}
		saved = append(saved, rowText(values))
		return nil
	})
	slices.Sort(saved)
	return saved, err
}

// rowText writes each value with its type: SQLite keeps "1", 1 and the bytes of "1" apart.
func rowText(values []any) string {
	var row strings.Builder
	for _, v := range values {
		switch v := v.(type) {
		case string, []byte:
			fmt.Fprintf(&row, "%T:%q ", v, v)
		default:
			fmt.Fprintf(&row, "%T:%v ", v, v)
		}
	}
	return row.String()
}

func (a *answers) addFiles(ctx context.Context, data, folder, name string) error {
	root, n := filepath.Join(data, folder), 0
	return filepath.WalkDir(root, func(path string, d fs.DirEntry, err error) error {
		if err == nil {
			err = ctx.Err()
		}
		if errors.Is(err, fs.ErrNotExist) && path == root {
			return nil // this data has none
		}
		if err != nil || d.IsDir() {
			return err
		}
		text, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		rel, err := filepath.Rel(root, path)
		if err != nil {
			return err
		}
		n++
		return a.add(fmt.Sprintf("saved %s %d", name, n), rel+"\n"+string(text))
	})
}
