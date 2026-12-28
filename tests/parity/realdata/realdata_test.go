package main

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"

	"github.com/Adeel0-0/agent-orchestra/internal/app"
)

const secret = "Geheimnis"

// makeData is a data folder with made-up content, and the project it names.
func makeData(t *testing.T) (data, project string) {
	t.Helper()
	data, project = filepath.Join(t.TempDir(), "data"), t.TempDir()
	store, err := app.OpenStore(data, app.StoreOptions{})
	if err != nil {
		t.Fatal(err)
	}
	defer store.Close()
	p, err := store.AddProject(project)
	if err != nil {
		t.Fatal(err)
	}
	for _, status := range []string{"idle", "running"} { // the second was cut off by a crash
		s, err := store.CreateSession(p.ID, "codex", nil, "edit", nil, nil)
		if err != nil {
			t.Fatal(err)
		}
		for _, event := range []map[string]any{
			{"type": "message.user", "text": secret + " umlauts äöü <b>&\u2028"},
			{"type": "tool.started", "id": "1", "name": secret, "input": map[string]any{"type": strings.ToLower(secret), "n": 1.5}},
			{"type": "turn.completed", "stop_reason": "end_turn"},
		} {
			if _, err := store.Append(s.ID, event, nil); err != nil {
				t.Fatal(err)
			}
		}
		png, _ := base64.StdEncoding.DecodeString("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==")
		if _, err := store.SaveAttachments(s.ID, []any{map[string]any{"media_type": "image/png", "data": base64.StdEncoding.EncodeToString(png)}}); err != nil {
			t.Fatal(err)
		}
		if err := store.UpdateSession(s.ID, map[string]any{"status": status}); err != nil {
			t.Fatal(err)
		}
	}
	return data, project
}

// build makes Go's program; change edits one of its files first.
func build(t *testing.T, file string, change func(string) string) string {
	t.Helper()
	root, err := filepath.Abs("../../..")
	if err != nil {
		t.Fatal(err)
	}
	program := filepath.Join(t.TempDir(), "orchestra")
	if runtime.GOOS == "windows" {
		program += ".exe"
	}
	args := []string{"build", "-o", program}
	if change != nil {
		original := filepath.Join(root, filepath.FromSlash(file))
		text, err := os.ReadFile(original)
		if err != nil {
			t.Fatal(err)
		}
		changed := change(string(text))
		if changed == string(text) {
			t.Fatal("the program was not changed")
		}
		dir := t.TempDir()
		edited, overlay := filepath.Join(dir, "edited.go"), filepath.Join(dir, "overlay.json")
		list, _ := json.Marshal(map[string]any{"Replace": map[string]string{original: edited}})
		if err := os.WriteFile(edited, []byte(changed), 0o600); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(overlay, list, 0o600); err != nil {
			t.Fatal(err)
		}
		args = append(args, "-overlay", overlay)
	}
	cmd := exec.Command("go", append(args, "./cmd/orchestra")...)
	cmd.Dir = root
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("%v\n%s", err, out)
	}
	return program
}

// picture describes every file below the folders: size, time and content, by name.
func picture(t *testing.T, folders ...string) map[string]string {
	t.Helper()
	all := map[string]string{}
	for _, folder := range folders {
		err := filepath.WalkDir(folder, func(path string, d fs.DirEntry, err error) error {
			if err != nil {
				return err
			}
			// Not d.Info(): on Windows a folder's list shows a file's new time only after
			// somebody opened the file.
			info, err := os.Lstat(path)
			if err != nil {
				return err
			}
			var text []byte
			if info.Mode().IsRegular() {
				if text, err = os.ReadFile(path); err != nil {
					return err
				}
			}
			all[path] = fmt.Sprintf("%v, %d bytes, %v, sum %x", info.Mode(), info.Size(), info.ModTime(), sha256.Sum256(text))
			return nil
		})
		if err != nil {
			t.Fatal(err)
		}
	}
	return all
}

func TestNoDifferencesAndTheDataIsLeftAlone(t *testing.T) {
	data, project := makeData(t)
	temp := t.TempDir()
	t.Setenv("TMPDIR", temp)
	t.Setenv("TMP", temp)
	t.Setenv("TEMP", temp)
	if err := os.WriteFile(filepath.Join(data, "attachments", "desktop.ini"), []byte("x"), 0o600); err != nil {
		t.Fatal(err)
	}
	program := build(t, "", nil)
	other := program
	if rust := os.Getenv("PARITY_CANDIDATE"); rust != "" { // the comparison suite's Rust program
		other = rust
	}
	before := picture(t, data, project)
	var out bytes.Buffer
	same, err := run(context.Background(), program, other, data, &out)
	if err != nil || !same {
		t.Fatalf("same %v, %v\n%s", same, err, out.String())
	}
	if !strings.Contains(out.String(), "1 projects, 2 sessions, 6 events, 0 races and relays, 2 attachments") {
		t.Errorf("not everything was found:\n%s", out.String())
	}
	after := picture(t, data, project)
	for path, was := range before {
		if after[path] != was {
			t.Errorf("changed: %s\n  before %s\n  after  %s", path, was, after[path])
		}
	}
	for path := range after {
		if _, ok := before[path]; !ok {
			t.Errorf("new: %s", path)
		}
	}
	if left, _ := filepath.Glob(filepath.Join(temp, "orchestra-realdata-*")); len(left) > 0 {
		t.Errorf("left behind: %v", left)
	}
}

func TestDifferencesAreFoundAndShownWithoutText(t *testing.T) {
	data, _ := makeData(t)
	good := build(t, "", nil)
	for name, c := range map[string]struct {
		file, from, to string
		want           string
	}{
		"nothing that is compared": {"internal/app/server.go", `"native_folder_picker"`, `"native_folder_picker_"`, ""}, // not asked for
		"the sessions":             {"internal/app/store.go", "`json:\"player\"`", "`json:\"players\"`", "sessions of project 1"},
		"a transcript":             {"internal/app/store.go", `"stop_reason": "interrupted"`, `"stop_reason": "Interrupted"`, "saved transcript"},
		"a content type":           {"internal/app/server.go", `w.Header().Set("Content-Type", media)`, `w.Header().Set("Content-Type", media+"x")`, "attachment 1"},
	} {
		t.Run(name, func(t *testing.T) {
			bad := build(t, c.file, func(s string) string { return strings.Replace(s, c.from, c.to, 1) })
			var out bytes.Buffer
			same, err := run(context.Background(), good, bad, data, &out)
			if err != nil {
				t.Fatal(err)
			}
			if same != (c.want == "") || !strings.Contains(out.String(), c.want) {
				t.Errorf("same %v\n%s", same, out.String())
			}
			if strings.Contains(strings.ToLower(out.String()), strings.ToLower(secret)) {
				t.Errorf("text from the data is shown:\n%s", out.String())
			}
		})
	}
}

func TestDataInUseIsRefused(t *testing.T) {
	data, _ := makeData(t)
	store, err := app.OpenStore(data, app.StoreOptions{})
	if err != nil {
		t.Fatal(err)
	}
	defer store.Close()
	if _, err := run(context.Background(), os.Args[0], os.Args[0], data, new(bytes.Buffer)); err == nil || !strings.Contains(err.Error(), "Close it first") {
		t.Fatalf("got %v", err)
	}
}

func TestOnlyTimesSinceTheStartAreHidden(t *testing.T) {
	data, _ := makeData(t)
	what, err := readContents(context.Background(), data)
	if err != nil {
		t.Fatal(err)
	}
	now := what.started.Unix()
	got := hideNow(fmt.Sprintf(`{"a":%d.25,"b":%d.5,"c":12}`, now+3, now-9), what.started)
	if want := fmt.Sprintf(`{"a":<now>,"b":%d.5,"c":12}`, now-9); got != want {
		t.Fatalf("got %s, want %s", got, want)
	}
}

// A link would lead outside the data, and leaving it out would hide that it wasn't compared.
func TestLinksInTheDataAreRefused(t *testing.T) {
	data, _ := makeData(t)
	folder, moved := filepath.Join(data, "attachments"), filepath.Join(t.TempDir(), "moved")
	if err := os.Rename(folder, moved); err != nil {
		t.Fatal(err)
	}
	if runtime.GOOS == "windows" {
		if out, err := exec.Command("cmd", "/c", "mklink", "/J", folder, moved).CombinedOutput(); err != nil {
			t.Fatalf("%v: %s", err, out)
		}
	} else if err := os.Symlink(moved, folder); err != nil {
		t.Fatal(err)
	}
	_, err := run(context.Background(), os.Args[0], os.Args[0], data, new(bytes.Buffer))
	if err == nil || !strings.Contains(err.Error(), "holds a link") {
		t.Fatalf("got %v", err)
	}
}

func TestStoppingLeavesNoCopy(t *testing.T) {
	data, _ := makeData(t)
	temp := t.TempDir()
	t.Setenv("TMPDIR", temp)
	t.Setenv("TMP", temp)
	t.Setenv("TEMP", temp)
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if _, err := run(ctx, os.Args[0], os.Args[0], data, new(bytes.Buffer)); err == nil || err.Error() != "stopped" {
		t.Fatalf("got %v", err)
	}
	if left, _ := os.ReadDir(temp); len(left) > 0 {
		t.Fatalf("left behind: %v", left)
	}
}

func TestErrorsShowNoPaths(t *testing.T) {
	missing := filepath.Join(t.TempDir(), secret)
	_, open := os.Open(missing)
	for _, err := range []error{open, fmt.Errorf("sql: %s", secret), fmt.Errorf("%s: %w", secret, context.DeadlineExceeded)} {
		if got := withoutPaths("reading", err).Error(); strings.Contains(got, secret) || !strings.HasPrefix(got, "reading") {
			t.Errorf("shown: %s", got)
		}
	}
	if _, err := run(context.Background(), os.Args[0], os.Args[0], missing, new(bytes.Buffer)); err == nil || strings.Contains(err.Error(), secret) {
		t.Errorf("shown: %v", err)
	}
}

func TestAMissingProgramIsNamed(t *testing.T) {
	for option, programs := range map[string][2]string{"-go": {"missing", os.Args[0]}, "-rust": {os.Args[0], "missing"}} {
		_, err := run(context.Background(), programs[0], programs[1], t.TempDir(), new(bytes.Buffer))
		if err == nil || !strings.HasSuffix(err.Error(), "given with "+option) {
			t.Errorf("%s: got %v", option, err)
		}
	}
}

func TestEmptyDataProvesNothing(t *testing.T) {
	data := filepath.Join(t.TempDir(), "data")
	store, err := app.OpenStore(data, app.StoreOptions{})
	if err != nil {
		t.Fatal(err)
	}
	store.Close()
	same, err := run(context.Background(), os.Args[0], os.Args[0], data, new(bytes.Buffer))
	if same || err == nil || !strings.Contains(err.Error(), "nothing to compare") {
		t.Fatalf("same %v, %v", same, err)
	}
}

func TestRowsKeepTheirTypes(t *testing.T) {
	seen := map[string]bool{}
	for _, v := range []any{"1", []byte("1"), int64(1), 1.5, int64(-1), int64(5000000), int64(9000000), nil, ""} {
		if text := rowText([]any{v}); seen[text] {
			t.Errorf("%T %v looks like another value: %s", v, v, text)
		} else {
			seen[text] = true
		}
	}
}

func TestSearchWordsComeFromAllOverTheData(t *testing.T) {
	data, _ := makeData(t)
	store, err := app.OpenStore(data, app.StoreOptions{})
	if err != nil {
		t.Fatal(err)
	}
	projects, err := store.Projects()
	if err != nil {
		t.Fatal(err)
	}
	s, err := store.CreateSession(projects[0].ID, "codex", nil, "edit", nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 400; i++ {
		text := "early" + strings.Repeat("x", i%20)
		if i >= 300 {
			text = "later" + strings.Repeat("y", i%20)
		}
		if _, err := store.Append(s.ID, map[string]any{"type": "text.delta", "text": text}, nil); err != nil {
			t.Fatal(err)
		}
	}
	store.Close()
	what, err := readContents(context.Background(), data)
	if err != nil {
		t.Fatal(err)
	}
	if all := strings.Join(what.words, " "); !strings.Contains(all, "later") || !strings.Contains(all, "early") {
		t.Fatalf("words: %s", all)
	}
}
