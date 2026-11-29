package app

import (
	"context"
	"encoding/base64"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"

	"github.com/Adeel0-0/agent-orchestra/internal/players"
)

var testPNG, _ = base64.StdEncoding.DecodeString(
	"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==")

func pngInput() map[string]any {
	return map[string]any{"media_type": "image/png", "data": base64.StdEncoding.EncodeToString(testPNG)}
}

func TestAttachmentsAreCheckedStoredAndServedByName(t *testing.T) {
	root, project := tempLayout(t)
	store := openTestStore(t, filepath.Join(root, "data"))
	defer store.Close()
	pid := must[Project](t)(store.AddProject(project)).ID
	sid := must[Session](t)(store.CreateSession(pid, "codex", nil, "edit", nil, nil)).ID

	saved, err := store.SaveAttachments(sid, []any{pngInput()})
	if err != nil || len(saved) != 1 {
		t.Fatalf("saved %v err %v", saved, err)
	}
	a := saved[0]
	if !attachmentFileName.MatchString(a.Name) || a.Image.MediaType != "image/png" {
		t.Fatalf("attachment %+v", a)
	}
	if !within(a.Image.Path, filepath.Join(root, "data", "attachments", sid)) || within(a.Image.Path, project) {
		t.Fatalf("stored at %s", a.Image.Path)
	}
	if got, _ := os.ReadFile(a.Image.Path); string(got) != string(testPNG) {
		t.Fatal("stored bytes differ")
	}
	path, media, err := store.AttachmentPath(sid, a.Name)
	if err != nil || path != a.Image.Path || media != "image/png" {
		t.Fatalf("lookup %s %s %v", path, media, err)
	}
	other := must[Session](t)(store.CreateSession(pid, "codex", nil, "edit", nil, nil)).ID
	for _, bad := range [][2]string{{sid, "../" + a.Name}, {sid, "x.png"}, {other, a.Name}, {sid, strings.Replace(a.Name, ".png", ".exe", 1)}} {
		if _, _, err := store.AttachmentPath(bad[0], bad[1]); err == nil {
			t.Errorf("lookup %v succeeded", bad)
		}
	}
}

func TestAttachmentsRejectWrongTypesSizesAndCounts(t *testing.T) {
	root, project := tempLayout(t)
	store := openTestStore(t, filepath.Join(root, "data"))
	defer store.Close()
	pid := must[Project](t)(store.AddProject(project)).ID
	sid := must[Session](t)(store.CreateSession(pid, "codex", nil, "edit", nil, nil)).ID
	b64 := base64.StdEncoding.EncodeToString
	cases := map[string]any{
		"not a list":     "x",
		"too many":       []any{pngInput(), pngInput(), pngInput(), pngInput(), pngInput()},
		"html as png":    []any{map[string]any{"media_type": "image/png", "data": b64([]byte("<script>alert(1)</script>"))}},
		"png as jpeg":    []any{map[string]any{"media_type": "image/jpeg", "data": b64(testPNG)}},
		"svg":            []any{map[string]any{"media_type": "image/svg+xml", "data": b64([]byte("<svg/>"))}},
		"bad base64":     []any{map[string]any{"media_type": "image/png", "data": "%%%"}},
		"too large":      []any{map[string]any{"media_type": "image/png", "data": b64(append(append([]byte{}, testPNG...), make([]byte, maxImageBytes)...))}},
		"unknown fields": []any{map[string]any{"media_type": "image/png", "data": b64(testPNG), "path": "/etc/passwd"}},
	}
	for name, input := range cases {
		if _, err := store.SaveAttachments(sid, input); err == nil {
			t.Errorf("%s accepted", name)
		}
	}
	entries, _ := os.ReadDir(filepath.Join(root, "data", "attachments", sid))
	if len(entries) != 0 {
		t.Fatalf("rejected images left %d files", len(entries))
	}
}

// seeingPlayer is a controlled player that can look at images.
type seeingPlayer struct {
	*controlledPlayer
	mu  sync.Mutex
	got []players.Image
}

func (p *seeingPlayer) AcceptsImages() bool { return true }
func (p *seeingPlayer) SendWithImages(ctx context.Context, prompt string, images []players.Image, emit func(players.Event)) error {
	p.mu.Lock()
	p.got = images
	p.mu.Unlock()
	return p.controlledPlayer.Send(ctx, prompt, emit)
}

func TestAPIMessagesWithImages(t *testing.T) {
	seeing := &seeingPlayer{controlledPlayer: newControlledPlayer()}
	seeing.proceed.Set()
	blind := newControlledPlayer()
	f := newAPIFixture(t, func(c *Config) {
		c.Factory = func(s Session, _ string) (players.Player, error) {
			if s.Player == "claude" {
				return seeing, nil
			}
			return blind, nil
		}
	})
	pid := f.do("POST", "/api/projects", map[string]any{"path": f.project}, nil).json(t)["id"].(string)
	blindSID := f.do("POST", "/api/projects/"+pid+"/sessions", map[string]any{"player": "codex"}, nil).json(t)["id"].(string)
	r := f.do("POST", "/api/sessions/"+blindSID+"/messages", map[string]any{"prompt": "look", "images": []any{pngInput()}}, nil)
	if r.code != 400 || !strings.Contains(r.body, "cannot look at images") {
		t.Fatalf("blind agent: %d %s", r.code, r.body)
	}
	if entries, _ := os.ReadDir(filepath.Join(f.app.Store.Root(), "attachments", blindSID)); len(entries) != 0 {
		t.Fatal("refused image left on disk")
	}

	sid := f.do("POST", "/api/projects/"+pid+"/sessions", map[string]any{"player": "claude"}, nil).json(t)["id"].(string)
	r = f.do("POST", "/api/sessions/"+sid+"/messages", map[string]any{"prompt": "what is this?", "images": []any{pngInput()}}, nil)
	if r.code != 202 {
		t.Fatalf("message with image: %d %s", r.code, r.body)
	}
	f.app.Manager.Wait(sid)
	seeing.mu.Lock()
	got := seeing.got
	seeing.mu.Unlock()
	if len(got) != 1 || got[0].MediaType != "image/png" {
		t.Fatalf("player got %v", got)
	}
	user := must[[]Record](t)(f.app.Store.Events(sid, 0, 10))[0].Fields()
	images := user["images"].([]any)
	name := images[0].(map[string]any)["name"].(string)
	if strings.Contains(fmt.Sprint(user), "base64") || filepath.Base(got[0].Path) != name {
		t.Fatalf("journal %v", user)
	}
	r = f.do("GET", "/api/sessions/"+sid+"/attachments/"+name, nil, nil)
	if r.code != 200 || r.body != string(testPNG) || r.header.Get("Content-Type") != "image/png" || r.header.Get("X-Content-Type-Options") != "nosniff" {
		t.Fatalf("fetch: %d %q %v", r.code, r.header.Get("Content-Type"), r.header)
	}
	if r := f.do("GET", "/api/sessions/"+blindSID+"/attachments/"+name, nil, nil); r.code != 404 {
		t.Fatalf("another session's image: %d", r.code)
	}
}

func TestImagesAreNotStoredWhenTheSessionIsBusy(t *testing.T) {
	f := newAPIFixture(t, nil) // the controlled player waits until released
	pid := f.do("POST", "/api/projects", map[string]any{"path": f.project}, nil).json(t)["id"].(string)
	sid := f.do("POST", "/api/projects/"+pid+"/sessions", map[string]any{}, nil).json(t)["id"].(string)
	if r := f.do("POST", "/api/sessions/"+sid+"/messages", map[string]any{"prompt": "work"}, nil); r.code != 202 {
		t.Fatalf("first turn: %d %s", r.code, r.body)
	}
	r := f.do("POST", "/api/sessions/"+sid+"/messages", map[string]any{"prompt": "and this", "images": []any{pngInput()}}, nil)
	if r.code != 409 {
		t.Fatalf("busy session: %d %s", r.code, r.body)
	}
	if entries, _ := os.ReadDir(filepath.Join(f.app.Store.Root(), "attachments", sid)); len(entries) != 0 {
		t.Fatal("images stored for a turn that could not start")
	}
	f.player.proceed.Set()
	f.app.Manager.Wait(sid)
}
