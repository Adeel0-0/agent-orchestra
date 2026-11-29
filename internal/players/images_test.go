package players

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// tinyPNG is a 1x1 PNG.
var tinyPNG, _ = base64.StdEncoding.DecodeString(
	"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==")

func writeImage(t *testing.T) Image {
	t.Helper()
	path := filepath.Join(t.TempDir(), "0123456789abcdef.png")
	if err := os.WriteFile(path, tinyPNG, 0o600); err != nil {
		t.Fatal(err)
	}
	return Image{Path: path, MediaType: "image/png"}
}

func TestWhichPlayersAcceptImages(t *testing.T) {
	dir := t.TempDir()
	claude, _ := NewClaude(Options{Cwd: dir})
	exec, _ := NewCodex(Options{Cwd: dir})
	agy, _ := NewAntigravity(Options{Cwd: dir})
	app, _ := NewCodexApp(Options{Cwd: dir})
	if !claude.AcceptsImages() || !app.AcceptsImages() {
		t.Fatal("Claude Code and the Codex app server take images")
	}
	if exec.AcceptsImages() || agy.AcceptsImages() {
		t.Fatal("codex exec and Antigravity are not wired for images")
	}
}

func TestClaudeSendsImagesAsOneStreamJSONMessage(t *testing.T) {
	img := writeImage(t)
	argv, stdin, err := ClaudeBackend{}.BuildImageCommand("What is wrong here?", []Image{img}, Options{Permission: "edit"})
	if err != nil {
		t.Fatal(err)
	}
	joined := strings.Join(argv, " ")
	if !strings.Contains(joined, "--input-format stream-json") || !strings.Contains(joined, "--output-format stream-json") {
		t.Fatalf("argv %v", argv)
	}
	if strings.Contains(joined, img.Path) {
		t.Fatal("image path leaked into argv")
	}
	var msg struct {
		Type    string `json:"type"`
		Message struct {
			Role    string           `json:"role"`
			Content []map[string]any `json:"content"`
		} `json:"message"`
	}
	if stdin == nil || json.Unmarshal([]byte(*stdin), &msg) != nil || msg.Type != "user" || len(msg.Message.Content) != 2 {
		t.Fatalf("stdin %v", stdin)
	}
	src := msg.Message.Content[1]["source"].(map[string]any)
	if msg.Message.Content[0]["text"] != "What is wrong here?" || src["media_type"] != "image/png" ||
		src["data"] != base64.StdEncoding.EncodeToString(tinyPNG) {
		t.Fatalf("content %v", msg.Message.Content)
	}
	if _, _, err := (ClaudeBackend{}).BuildImageCommand("x", []Image{{Path: filepath.Join(t.TempDir(), "gone.png")}}, Options{}); err == nil {
		t.Fatal("missing image file accepted")
	}
}

func TestCodexAppSendsImagesAsLocalImageInput(t *testing.T) {
	img := writeImage(t)
	server := newFakeAppServer(t)
	p := newTestCodexApp(t, Options{}, server)
	rec := &recorder{}
	done := make(chan error, 1)
	go func() { done <- p.SendWithImages(context.Background(), "look", []Image{img}, rec.emit) }()
	_, turn := server.handshake("thread/start")
	input := turn["params"].(map[string]any)["input"].([]any)
	if len(input) != 2 || input[1].(map[string]any)["type"] != "localImage" || input[1].(map[string]any)["path"] != img.Path {
		t.Fatalf("input %v", input)
	}
	server.completeTurn("completed", "")
	<-done
}
