package openrouter

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/Adeel0-0/agent-orchestra/internal/players"
)

// storedImage writes an image where the server stores attachments.
func storedImage(t *testing.T, name string) string {
	t.Helper()
	dir := filepath.Join(t.TempDir(), "attachments", "0123456789abcdef0123456789abcdef")
	os.MkdirAll(dir, 0o700)
	path := filepath.Join(dir, name)
	os.WriteFile(path, []byte("png-bytes"), 0o600)
	return path
}

func imageRef(path string) map[string]any {
	return map[string]any{"type": "image_url", "image_url": map[string]any{"url": attachmentPrefix + path}}
}

func TestImagesStayReferencesInHistoryAndBecomeDataURLsInRequests(t *testing.T) {
	path := storedImage(t, "0123456789abcdef.png")
	if got := userContent("hi", nil); got != "hi" {
		t.Fatalf("plain prompt became %v", got)
	}
	content := userContent("what is this?", []players.Image{{Path: path, MediaType: "image/png"}})
	history := []any{map[string]any{"role": "user", "content": content}}
	saved := pyDumps(history, false)
	if !strings.Contains(saved, attachmentPrefix) || strings.Contains(saved, "base64") {
		t.Fatalf("history should hold a reference, not data: %s", saved)
	}
	sent := withImageData(history)
	parts := sent[0].(map[string]any)["content"].([]any)
	url := parts[1].(map[string]any)["image_url"].(map[string]any)["url"].(string)
	if url != "data:image/png;base64,cG5nLWJ5dGVz" {
		t.Fatalf("request image %q", url)
	}
	if !strings.HasPrefix(content.([]any)[1].(map[string]any)["image_url"].(map[string]any)["url"].(string), attachmentPrefix) {
		t.Fatal("history was modified")
	}
}

func TestOnlyTheLatestImagesAreSentAgain(t *testing.T) {
	old, recent := storedImage(t, "0000000000000000.png"), storedImage(t, "1111111111111111.png")
	history := []any{
		map[string]any{"role": "user", "content": []any{map[string]any{"type": "text", "text": "first"}, imageRef(old)}},
		map[string]any{"role": "assistant", "content": "seen"},
		map[string]any{"role": "user", "content": []any{map[string]any{"type": "text", "text": "second"}, imageRef(recent)}},
		map[string]any{"role": "tool", "tool_call_id": "t", "content": "ok"},
	}
	sent := pyDumps(withImageData(history), false)
	if strings.Count(sent, "data:image/png;base64,") != 1 {
		t.Fatalf("want exactly the latest image sent, got:\n%s", sent)
	}
	if !strings.Contains(sent, "earlier image") || strings.Contains(sent, attachmentPrefix) {
		t.Fatalf("older image not replaced:\n%s", sent)
	}
}

func TestOnlyStoredAttachmentsAreEverRead(t *testing.T) {
	dir := t.TempDir()
	secret := filepath.Join(dir, "id_rsa")
	os.WriteFile(secret, []byte("PRIVATE KEY"), 0o600)
	elsewhere := filepath.Join(dir, "0123456789abcdef.png") // right name, wrong folder
	os.WriteFile(elsewhere, []byte("PRIVATE KEY"), 0o600)
	for _, ref := range []string{secret, "relative/0123456789abcdef.png", elsewhere} {
		history := []any{map[string]any{"role": "user", "content": []any{imageRef(ref)}}}
		part := withImageData(history)[0].(map[string]any)["content"].([]any)[0].(map[string]any)
		if part["type"] != "text" || strings.Contains(pyDumps(part, false), "PRIVATE") {
			t.Fatalf("%s resolved to %v", ref, part)
		}
	}
}

func TestSummariesNeverCarryLocalImagePaths(t *testing.T) {
	path := storedImage(t, "0123456789abcdef.png")
	older := []map[string]any{{"role": "user", "content": []any{map[string]any{"type": "text", "text": "look"}, imageRef(path)}}}
	text := pyDumps(historyAny(withoutImages(older)), false)
	if strings.Contains(text, path) || strings.Contains(text, attachmentPrefix) || !strings.Contains(text, "[image]") {
		t.Fatalf("summary input: %s", text)
	}
}
