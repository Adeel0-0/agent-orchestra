package openrouter

import (
	"encoding/base64"
	"os"
	"path/filepath"
	"regexp"
	"strings"

	"github.com/Adeel0-0/agent-orchestra/internal/players"
)

// Images in the conversation history are stored as references to the files the
// server saved ("orchestra-attachment:<path>"), not as base64, so saved player state
// stays small. Only the most recent message's images are sent as data URLs; older
// ones become a short note, so long sessions do not resend every picture on every
// request (and images never need a place in the context-size estimate beyond one
// message).
const attachmentPrefix = "orchestra-attachment:"

// attachmentName is the file name the server gives stored images; only such files,
// inside an attachments/<session>/ folder, are ever read back.
var attachmentName = regexp.MustCompile(`^[0-9a-f]{16}\.(png|jpg|gif|webp)$`)

var mediaTypes = map[string]string{".png": "image/png", ".jpg": "image/jpeg", ".gif": "image/gif", ".webp": "image/webp"}

// userContent is a plain string without images, or text and image_url parts with them.
func userContent(prompt string, images []players.Image) any {
	if len(images) == 0 {
		return prompt
	}
	parts := []any{map[string]any{"type": "text", "text": prompt}}
	for _, img := range images {
		parts = append(parts, map[string]any{"type": "image_url", "image_url": map[string]any{"url": attachmentPrefix + img.Path}})
	}
	return parts
}

func attachmentPath(part any) (string, bool) {
	p, _ := part.(map[string]any)
	img, _ := p["image_url"].(map[string]any)
	url, _ := img["url"].(string)
	return strings.CutPrefix(url, attachmentPrefix)
}

// withImageData returns the messages for a request: the latest message with images
// gets them as data URLs, earlier image references become text notes. The history
// itself is never modified.
func withImageData(messages []any) []any {
	latest := -1
	for i, raw := range messages {
		m, _ := raw.(map[string]any)
		parts, _ := m["content"].([]any)
		for _, part := range parts {
			if _, ok := attachmentPath(part); ok {
				latest = i
			}
		}
	}
	return mapImageParts(messages, func(i int, path string) any {
		if i == latest {
			return resolveImage(path)
		}
		return map[string]any{"type": "text", "text": "[An earlier image was attached here.]"}
	})
}

// withoutImages replaces every image reference with "[image]", for text sent to the
// model such as the summary of older conversation (never local paths).
func withoutImages(history []map[string]any) []map[string]any {
	in := historyAny(history)
	out := mapImageParts(in, func(int, string) any { return map[string]any{"type": "text", "text": "[image]"} })
	result := make([]map[string]any, len(out))
	for i, m := range out {
		result[i], _ = m.(map[string]any)
	}
	return result
}

// mapImageParts copies messages, replacing each image reference part with replace().
func mapImageParts(messages []any, replace func(index int, path string) any) []any {
	out := make([]any, len(messages))
	for i, raw := range messages {
		out[i] = raw
		m, ok := raw.(map[string]any)
		if !ok {
			continue
		}
		parts, ok := m["content"].([]any)
		if !ok {
			continue
		}
		resolved := make([]any, len(parts))
		for j, part := range parts {
			if path, ok := attachmentPath(part); ok {
				resolved[j] = replace(i, path)
			} else {
				resolved[j] = part
			}
		}
		copied := make(map[string]any, len(m))
		for k, v := range m {
			copied[k] = v
		}
		copied["content"] = resolved
		out[i] = copied
	}
	return out
}

// resolveImage reads a stored attachment into a data URL part, or explains that it
// is gone. Only regular files named like attachments, directly inside an
// attachments/<session>/ folder, are read.
func resolveImage(path string) any {
	missing := map[string]any{"type": "text", "text": "[An image the user attached is no longer available.]"}
	if !filepath.IsAbs(path) || !attachmentName.MatchString(filepath.Base(path)) ||
		filepath.Base(filepath.Dir(filepath.Dir(path))) != "attachments" {
		return missing
	}
	if info, err := os.Lstat(path); err != nil || !info.Mode().IsRegular() {
		return missing
	}
	data, err := os.ReadFile(path)
	if err != nil {
		return missing
	}
	media := mediaTypes[strings.ToLower(filepath.Ext(path))]
	return map[string]any{"type": "image_url", "image_url": map[string]any{
		"url": "data:" + media + ";base64," + base64.StdEncoding.EncodeToString(data)}}
}
