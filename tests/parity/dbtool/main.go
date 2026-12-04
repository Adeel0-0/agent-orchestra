// Command dbtool opens an Orchestra data folder with the real Go store code, so the
// comparison suite can run it next to a matching Rust program (see db_test.go). It is a
// test tool: it is never built into a release, and it only uses made-up data.
//
// Every <dir> must be a full path; an empty or relative path exits with 2, so the tool
// can never reach the user's real data folder (~/.orchestra).
//
// Commands a candidate (Rust) tool must implement, with the same output:
//
//	dbtool add-event <dir> <session-id> <json-object>
//	    opens the store (OpenStore: server lock, recovery), appends the event the way
//	    the app does (Store.Append, no player state), closes, prints "added <seq>"
//	dbtool blocked <dir>
//	    opens the store, prints one line "blocked <session-id> <status> <project-id>"
//	    per blocked session (Store.BlockedSessions), sorted by session id, or "none"
//	dbtool begin-cleanup <dir> <session-id>
//	    opens the store, records a pending cleanup (Store.BeginCleanup), prints "ok"
//	dbtool end-turn <dir> <session-id> <status> clean|unclean
//	    opens the store, Store.EndTurn(sid, status, clean), prints "ok"
//	dbtool hold <dir>
//	    opens the store, prints "locked", keeps it open until stdin closes, closes
//
// Commands only the Go reference needs:
//
//	dbtool make <dir>   creates a data folder with sample data through the store API and
//	                    prints "project <name> <id>" and "session <title> <id>" lines
//	dbtool dump <dir>   prints everything a user would see as indented JSON (see dump)
//
// When another program holds the data folder's server lock, every command that opens
// the store prints "owned" and exits with 3 without changing anything. An unknown
// session exits with 1. Other failures print "error: ..." to stderr and exit with 1;
// wrong arguments exit with 2.
package main

import (
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/app"

	_ "modernc.org/sqlite"
)

const (
	exitError = 1
	exitUsage = 2
	exitOwned = 3
	// plausibleTime is how far from now a saved time may be before dump shows it.
	plausibleTime = 24 * time.Hour
)

type usageError struct{ msg string }

func (e usageError) Error() string { return e.msg }

func main() {
	err := run(os.Args[1:])
	var usage usageError
	switch {
	case err == nil:
	case errors.Is(err, app.ErrServerOwned):
		fmt.Println("owned")
		os.Exit(exitOwned)
	case errors.As(err, &usage):
		fmt.Fprintln(os.Stderr, "usage:", usage.msg)
		os.Exit(exitUsage)
	default:
		fmt.Fprintln(os.Stderr, "error:", err)
		os.Exit(exitError)
	}
}

func run(args []string) error {
	if len(args) < 2 {
		return usageError{"dbtool make|dump|add-event|blocked|begin-cleanup|end-turn|hold <dir> ..."}
	}
	dir := args[1]
	// An empty folder would make OpenStore use the user's real data folder.
	if dir == "" || !filepath.IsAbs(dir) {
		return usageError{"<dir> must be a full path"}
	}
	rest := args[2:]
	need := func(n int) error {
		if len(rest) != n {
			return usageError{fmt.Sprintf("%s takes %d arguments after <dir>", args[0], n)}
		}
		return nil
	}
	switch args[0] {
	case "make":
		if err := need(0); err != nil {
			return err
		}
		return makeData(dir)
	case "dump":
		if err := need(0); err != nil {
			return err
		}
		return dump(dir)
	case "add-event":
		if err := need(2); err != nil {
			return err
		}
		var event map[string]any
		if err := json.Unmarshal([]byte(rest[1]), &event); err != nil || event == nil {
			return usageError{"the event must be a JSON object"}
		}
		return withStore(dir, func(s *app.Store) error {
			rec, err := s.Append(rest[0], event, nil)
			if err != nil {
				return err
			}
			fmt.Println("added", rec.Seq)
			return nil
		})
	case "blocked":
		if err := need(0); err != nil {
			return err
		}
		return withStore(dir, printBlocked)
	case "begin-cleanup":
		if err := need(1); err != nil {
			return err
		}
		return withStore(dir, func(s *app.Store) error {
			if _, err := s.Session(rest[0]); err != nil {
				return err
			}
			if err := s.BeginCleanup(rest[0]); err != nil {
				return err
			}
			fmt.Println("ok")
			return nil
		})
	case "end-turn":
		if err := need(3); err != nil {
			return err
		}
		if rest[2] != "clean" && rest[2] != "unclean" {
			return usageError{"end-turn needs clean or unclean"}
		}
		return withStore(dir, func(s *app.Store) error {
			if _, err := s.Session(rest[0]); err != nil {
				return err
			}
			if err := s.EndTurn(rest[0], rest[1], rest[2] == "clean"); err != nil {
				return err
			}
			fmt.Println("ok")
			return nil
		})
	case "hold":
		if err := need(0); err != nil {
			return err
		}
		return withStore(dir, func(*app.Store) error {
			fmt.Println("locked")
			_, err := io.Copy(io.Discard, os.Stdin)
			return err
		})
	}
	return usageError{fmt.Sprintf("unknown command %q", args[0])}
}

// withStore opens the data folder the way the app does, runs f and closes it.
func withStore(dir string, f func(*app.Store) error) error {
	s, err := app.OpenStore(dir, app.StoreOptions{})
	if err != nil {
		return err
	}
	return errors.Join(f(s), s.Close())
}

func printBlocked(s *app.Store) error {
	blocked, err := s.BlockedSessions()
	if err != nil {
		return err
	}
	if len(blocked) == 0 {
		fmt.Println("none")
		return nil
	}
	sort.Slice(blocked, func(i, j int) bool { return blocked[i].ID < blocked[j].ID })
	for _, b := range blocked {
		fmt.Println("blocked", b.ID, b.Status, b.ProjectID)
	}
	return nil
}

// ---- make

func ptr(s string) *string { return &s }

// makeData builds sample data with the same store calls the app makes.
func makeData(dir string) error {
	folders := map[string]string{}
	for _, name := range []string{"alpha", "beta", "alpha-worktree"} {
		folders[name] = filepath.Join(dir, "folders", name)
		if err := os.MkdirAll(folders[name], 0o700); err != nil {
			return err
		}
	}
	return withStore(dir, func(s *app.Store) error {
		alpha, err := s.AddProject(folders["alpha"])
		if err != nil {
			return err
		}
		beta, err := s.AddProject(folders["beta"])
		if err != nil {
			return err
		}
		fmt.Println("project", alpha.Name, alpha.ID)
		fmt.Println("project", beta.Name, beta.ID)
		if _, err := s.SetSettings(map[string]any{"default_player": "claude", "permission": "full"}); err != nil {
			return err
		}
		m := maker{s: s}
		user := func(text string) map[string]any { return map[string]any{"type": "message.user", "text": text} }
		done := func(reason string) map[string]any {
			return map[string]any{"type": "turn.completed", "stop_reason": reason}
		}

		// A finished turn whose cleanup was confirmed: idle, not blocked.
		idle := m.session(alpha.ID, "codex", nil, "Café ☕ plan", nil, nil)
		m.events(idle, user("Grüße, 世界 — naïve café 🎉"),
			map[string]any{"type": "text.delta", "text": "Quote \" backslash \\ tab \t newline \n control \x01 é"},
			map[string]any{"type": "tool.started", "id": "t1", "name": "read_file",
				"input": `{"path": "C:\\tmp\\ü.txt", "lines": [1, 2]}`},
			done("end_turn"))
		m.endTurn(idle, "idle", true)

		// A turn still running when the server stopped: the next open interrupts it.
		running := m.session(alpha.ID, "claude", ptr("claude-model-x"), "Running turn", nil, nil)
		m.events(running, user("Start the build, s'il vous plaît"))

		// The turn's last event was saved, but not that its cleanup was confirmed.
		pending := m.session(alpha.ID, "codex", nil, "Pending cleanup", nil, nil)
		m.events(pending, user("Run the tests"), done("end_turn"))

		// Cleanup failed: blocked by its status and its record.
		failed := m.session(alpha.ID, "antigravity", nil, "Cleanup failed", nil, nil)
		m.events(failed, user("Lint"), done("error"))
		m.endTurn(failed, "cleanup_failed", false)

		// A merged isolated session whose Verify never confirmed its cleanup: it stays
		// merged and still blocks the folder.
		merged := m.session(alpha.ID, "codex", nil, "Merged with pending", ptr(folders["alpha-worktree"]),
			ptr("0123456789abcdef0123456789abcdef01234567"))
		if m.err == nil {
			m.err = s.BeginCleanup(merged)
		}
		if m.err == nil {
			m.err = s.UpdateSession(merged, map[string]any{"status": "merged"})
		}

		// Project beta: nothing blocked.
		router := m.session(beta.ID, "openrouter", ptr("vendor/model-ü"), "Router ✓", nil, nil)
		m.events(router, map[string]any{"type": "session.started", "backend_session_id": "backend-1", "model": "vendor/model-ü"},
			user("Résumé, bitte"),
			map[string]any{"type": "tool.output", "id": "t2",
				"chunk": map[string]any{"json": `{"a": [1, "two", null]}`, "list": []any{1, "zwei", nil, true}, "ключ": "значение"}})
		if m.err == nil {
			_, m.err = s.Append(router, done("end_turn"), map[string]any{"history": []any{"résumé"}, "turns": 1})
		}
		m.endTurn(router, "idle", true)

		cancelled := m.session(beta.ID, "claude", nil, "Cancelled", nil, nil)
		m.events(cancelled, user("Stop me"), done("cancelled"))
		m.endTurn(cancelled, "cancelled", true)

		m.session(beta.ID, "codex", nil, "Fresh", nil, nil)

		// A race still running when the server stopped: the next open interrupts it.
		if m.err == nil {
			_, m.err = s.CreateRun(alpha.ID, "race", app.RunState{Prompt: "Compare ✓ ünïcode"})
		}
		return m.err
	})
}

// maker keeps the first error, so makeData reads as a list of steps.
type maker struct {
	s   *app.Store
	err error
}

func (m *maker) session(pid, player string, mdl *string, title string, worktree, base *string) string {
	if m.err != nil {
		return ""
	}
	var modelValue any
	if mdl != nil {
		modelValue = *mdl
	}
	x, err := m.s.CreateSessionIn(pid, player, modelValue, "edit", title, base, worktree)
	if err != nil {
		m.err = err
		return ""
	}
	fmt.Println("session", title, x.ID)
	return x.ID
}

func (m *maker) events(sid string, events ...map[string]any) {
	for _, e := range events {
		if m.err != nil {
			return
		}
		_, m.err = m.s.Append(sid, e, nil)
	}
}

func (m *maker) endTurn(sid, status string, clean bool) {
	if m.err == nil {
		m.err = m.s.EndTurn(sid, status, clean)
	}
}

// ---- dump

// The dump leaves out only values that must differ between two runs of make, each
// checked first (see the README):
//   - project and session ids are random: sessions are named by title, projects by name;
//   - saved times (last_opened, created, updated, event timestamps) become "<time>" when
//     they are plain seconds within a day of now. Event times must not go back within a
//     session, and updated must not be before created; otherwise "<time:...>" says why;
//   - folder paths are shown relative to <dir>.
//
// Lists the app returns in time order are sorted by name instead, because two runs can
// save the same time and then tie.
type dumpOut struct {
	Files          []string        `json:"files"`
	Projects       []projectOut    `json:"projects"`
	BlockedSession []string        `json:"blocked_sessions"`
	CleanupPending []string        `json:"cleanup_pending"`
	Settings       json.RawMessage `json:"settings"`
	Schema         []string        `json:"schema"`
	Integrity      string          `json:"integrity"`
	ForeignKeys    int             `json:"foreign_key_problems"`
}

type projectOut struct {
	Name       string       `json:"name"`
	Path       string       `json:"path"`
	LastOpened string       `json:"last_opened"`
	Blocked    bool         `json:"blocked"`
	Sessions   []sessionOut `json:"sessions"`
	Runs       []runOut     `json:"runs"`
}

type sessionOut struct {
	Title            string          `json:"title"`
	Player           string          `json:"player"`
	Model            *string         `json:"model"`
	Worktree         *string         `json:"worktree"`
	BackendSessionID *string         `json:"backend_session_id"`
	Status           string          `json:"status"`
	Permission       string          `json:"permission"`
	BaseCommit       *string         `json:"base_commit"`
	Created          string          `json:"created"`
	Updated          string          `json:"updated"`
	Blocked          bool            `json:"blocked"`
	LastSeq          int64           `json:"last_seq"`
	Events           []string        `json:"events"`
	Transcript       string          `json:"transcript"`
	PlayerState      json.RawMessage `json:"player_state"`
}

type runOut struct {
	Kind    string          `json:"kind"`
	Status  string          `json:"status"`
	State   json.RawMessage `json:"state"`
	Created string          `json:"created"`
	Updated string          `json:"updated"`
}

var timestampAtEnd = regexp.MustCompile(`, "timestamp": ([^,{}]+)\}$`)

func dump(dir string) error {
	// Read the files before opening: opening repairs transcripts and changes the files.
	files, transcripts, err := listFiles(dir)
	if err != nil {
		return err
	}
	return withStore(dir, func(s *app.Store) error {
		d := dumpOut{BlockedSession: []string{}, CleanupPending: []string{}}
		titles := map[string]string{}
		projects, err := s.Projects()
		if err != nil {
			return err
		}
		names := map[string]string{}
		for _, p := range projects {
			names[p.ID] = p.Name
			po, err := dumpProject(s, dir, p, titles, transcripts)
			if err != nil {
				return err
			}
			d.Projects = append(d.Projects, po)
		}
		sort.Slice(d.Projects, func(i, j int) bool { return d.Projects[i].Name < d.Projects[j].Name })
		for i, f := range files {
			for id, title := range titles {
				f = strings.ReplaceAll(f, id, "<"+title+">")
			}
			files[i] = f
		}
		sort.Strings(files)
		d.Files = files
		blocked, err := s.BlockedSessions()
		if err != nil {
			return err
		}
		for _, b := range blocked {
			d.BlockedSession = append(d.BlockedSession, names[b.ProjectID]+" / "+titles[b.ID]+" / "+relative(dir, b.Path))
		}
		sort.Strings(d.BlockedSession)
		settings, err := s.Settings()
		if err != nil {
			return err
		}
		if d.Settings, err = json.Marshal(settings); err != nil {
			return err
		}
		if err := rawChecks(dir, titles, &d); err != nil {
			return err
		}
		enc := json.NewEncoder(os.Stdout)
		enc.SetEscapeHTML(false)
		enc.SetIndent("", "  ")
		return enc.Encode(d)
	})
}

func dumpProject(s *app.Store, dir string, p app.Project, titles map[string]string, transcripts map[string][]byte) (projectOut, error) {
	po := projectOut{Name: p.Name, Path: relative(dir, p.Path), LastOpened: showTime(p.LastOpened), Sessions: []sessionOut{}, Runs: []runOut{}}
	sessions, err := s.Sessions(p.ID)
	if err != nil {
		return po, err
	}
	for _, x := range sessions {
		titles[x.ID] = x.Title
		so := sessionOut{Title: x.Title, Player: x.Player, Model: x.Model, BackendSessionID: x.BackendSessionID,
			Status: x.Status, Permission: x.Permission, BaseCommit: x.BaseCommit,
			Created: showTime(x.Created), Updated: showTime(x.Updated), Events: []string{}}
		if x.Updated < x.Created {
			so.Updated = "<time:before-created>"
		}
		if x.Worktree != nil {
			so.Worktree = ptr(relative(dir, *x.Worktree))
		}
		if so.Blocked, err = s.Blocked(x.ID); err != nil {
			return po, err
		}
		po.Blocked = po.Blocked || so.Blocked
		if so.LastSeq, err = s.LastSeq(x.ID); err != nil {
			return po, err
		}
		records, err := s.Events(x.ID, 0, 1000)
		if err != nil {
			return po, err
		}
		var journal strings.Builder
		previous := 0.0
		for _, r := range records {
			journal.WriteString(r.Payload + "\n")
			so.Events = append(so.Events, hideTimestamp(r.Payload, &previous))
		}
		so.Transcript = transcriptState(transcripts, x.ID, journal.String())
		state, err := s.PlayerState(x.ID)
		if err != nil {
			return po, err
		}
		if so.PlayerState, err = json.Marshal(state); err != nil {
			return po, err
		}
		po.Sessions = append(po.Sessions, so)
	}
	sort.Slice(po.Sessions, func(i, j int) bool { return po.Sessions[i].Title < po.Sessions[j].Title })
	runs, err := s.Runs(p.ID)
	if err != nil {
		return po, err
	}
	for _, r := range runs {
		state, err := json.Marshal(r.State)
		if err != nil {
			return po, err
		}
		po.Runs = append(po.Runs, runOut{Kind: r.Kind, Status: r.Status, State: state,
			Created: showTime(r.Created), Updated: showTime(r.Updated)})
	}
	sort.Slice(po.Runs, func(i, j int) bool { return po.Runs[i].Kind < po.Runs[j].Kind })
	return po, nil
}

// transcriptState compares sessions/<sid>.jsonl, as it was before this dump opened the
// store, with the journal.
func transcriptState(transcripts map[string][]byte, sid, journal string) string {
	data, ok := transcripts[sid]
	switch {
	case !ok && journal == "":
		return "none"
	case !ok:
		return "missing"
	case string(data) == journal:
		return "matches journal"
	}
	return "differs from journal"
}

// hideTimestamp replaces the payload's trailing timestamp, after checking it.
func hideTimestamp(payload string, previous *float64) string {
	m := timestampAtEnd.FindStringSubmatchIndex(payload)
	if m == nil {
		return payload
	}
	text := payload[m[2]:m[3]]
	shown := checkedTime(text)
	if shown == "<time>" {
		value, _ := strconv.ParseFloat(text, 64)
		if value < *previous {
			shown = "<time:before-previous-event>"
		}
		*previous = value
	}
	return payload[:m[2]] + shown + payload[m[3]:]
}

var secondsText = regexp.MustCompile(`^[1-9][0-9]{9}(\.[0-9]+)?$`)

// checkedTime returns "<time>" for plain seconds within a day of now, else the text.
func checkedTime(text string) string {
	value, err := strconv.ParseFloat(text, 64)
	if err != nil || !secondsText.MatchString(text) {
		return text
	}
	now := float64(time.Now().UnixNano()) / 1e9
	if value < now-plausibleTime.Seconds() || value > now+60 {
		return text
	}
	return "<time>"
}

func showTime(v float64) string { return checkedTime(strconv.FormatFloat(v, 'f', -1, 64)) }

// relative shows a stored folder path relative to dir.
func relative(dir, path string) string {
	base := dir
	if real, err := filepath.EvalSymlinks(dir); err == nil {
		base = real
	}
	for _, b := range []string{base, dir} {
		if len(path) > len(b) && strings.EqualFold(path[:len(b)], b) && os.IsPathSeparator(path[len(b)]) {
			return "<dir>/" + filepath.ToSlash(path[len(b)+1:])
		}
	}
	return path
}

// listFiles lists every file under dir except the sample project folders, with the
// contents of server.lock, and reads the transcripts.
func listFiles(dir string) ([]string, map[string][]byte, error) {
	var files []string
	transcripts := map[string][]byte{}
	err := filepath.WalkDir(dir, func(path string, e os.DirEntry, err error) error {
		if err != nil {
			return err
		}
		rel, err := filepath.Rel(dir, path)
		if err != nil {
			return err
		}
		rel = filepath.ToSlash(rel)
		if e.IsDir() {
			if rel == "folders" {
				return filepath.SkipDir
			}
			return nil
		}
		data, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		switch {
		case rel == "server.lock":
			rel += " = " + strconv.Quote(string(data))
		case strings.HasPrefix(rel, "sessions/") && strings.HasSuffix(rel, ".jsonl"):
			transcripts[strings.TrimSuffix(strings.TrimPrefix(rel, "sessions/"), ".jsonl")] = data
		}
		files = append(files, rel)
		return nil
	})
	return files, transcripts, err
}

// rawChecks reads what the store API does not show: the cleanup_pending records, the
// schema and SQLite's own checks. It reads only, while the store holds the lock.
func rawChecks(dir string, titles map[string]string, d *dumpOut) error {
	db, err := sql.Open("sqlite", "file:"+filepath.ToSlash(filepath.Join(dir, "orchestra.db"))+"?mode=ro")
	if err != nil {
		return err
	}
	defer db.Close()
	rows, err := db.Query("SELECT session_id FROM cleanup_pending")
	if err != nil {
		return err
	}
	for rows.Next() {
		var sid string
		if err := rows.Scan(&sid); err != nil {
			rows.Close()
			return err
		}
		title, ok := titles[sid]
		if !ok {
			title = "<unknown session>"
		}
		d.CleanupPending = append(d.CleanupPending, title)
	}
	if err := errors.Join(rows.Err(), rows.Close()); err != nil {
		return err
	}
	sort.Strings(d.CleanupPending)
	rows, err = db.Query("SELECT type || ' ' || name || ': ' || COALESCE(sql, '') FROM sqlite_master")
	if err != nil {
		return err
	}
	for rows.Next() {
		var line string
		if err := rows.Scan(&line); err != nil {
			rows.Close()
			return err
		}
		d.Schema = append(d.Schema, line)
	}
	if err := errors.Join(rows.Err(), rows.Close()); err != nil {
		return err
	}
	sort.Strings(d.Schema)
	if err := db.QueryRow("PRAGMA integrity_check").Scan(&d.Integrity); err != nil {
		return err
	}
	rows, err = db.Query("PRAGMA foreign_key_check")
	if err != nil {
		return err
	}
	for rows.Next() {
		d.ForeignKeys++
	}
	return errors.Join(rows.Err(), rows.Close())
}
