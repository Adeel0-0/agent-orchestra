package app

import (
	"bytes"
	"encoding/base64"
	"errors"
	"os"
	"path/filepath"
	"regexp"
	"strings"

	"github.com/Adeel0-0/agent-orchestra/internal/model"
	"github.com/Adeel0-0/agent-orchestra/internal/players"
)

// Pasted images. They are checked by their content (not just the declared type),
// stored in Orchestra's data folder under attachments/<session>/ (never inside the
// project, so agents and commits cannot see them by accident) and named randomly.
// The journal records only the names.

const (
	maxImages       = 4
	maxImageBytes   = 5 << 20
	maxMessageBytes = 32 << 20 // a message body with images, base64 encoded
	attachmentsDir  = "attachments"
)

// Attachment is one stored image of a prompt.
type Attachment struct {
	Name  string
	Image players.Image
}

var attachmentFileName = regexp.MustCompile(`^[0-9a-f]{16}\.(png|jpg|gif|webp)$`)

var imageExt = map[string]string{"image/png": ".png", "image/jpeg": ".jpg", "image/gif": ".gif", "image/webp": ".webp"}

// sniffImage reports which supported image format data is, or "".
func sniffImage(data []byte) string {
	switch {
	case bytes.HasPrefix(data, []byte("\x89PNG\r\n\x1a\n")):
		return "image/png"
	case bytes.HasPrefix(data, []byte{0xFF, 0xD8, 0xFF}):
		return "image/jpeg"
	case bytes.HasPrefix(data, []byte("GIF87a")), bytes.HasPrefix(data, []byte("GIF89a")):
		return "image/gif"
	case len(data) >= 12 && string(data[:4]) == "RIFF" && string(data[8:12]) == "WEBP":
		return "image/webp"
	}
	return ""
}

func (s *Store) attachmentFolder(sid string) string {
	return filepath.Join(s.root, attachmentsDir, sid)
}

// SaveAttachments checks and stores the images of a message body
// ([{"media_type": ..., "data": base64}]). Nothing is written unless all are valid.
func (s *Store) SaveAttachments(sid string, raw any) ([]Attachment, error) {
	if _, err := s.Session(sid); err != nil {
		return nil, err
	}
	list, ok := raw.([]any)
	if !ok || len(list) > maxImages {
		return nil, requestErr("images must be a list of up to 4 images")
	}
	type decoded struct {
		data  []byte
		media string
	}
	var images []decoded
	for _, item := range list {
		obj, ok := item.(map[string]any)
		if !ok || len(obj) != 2 {
			return nil, requestErr("each image must have exactly media_type and data")
		}
		media, _ := obj["media_type"].(string)
		encoded, _ := obj["data"].(string)
		if imageExt[media] == "" {
			return nil, requestErr("images must be PNG, JPEG, GIF or WebP")
		}
		if base64.StdEncoding.DecodedLen(len(encoded)) > maxImageBytes+3 {
			return nil, requestErr("each image must be at most 5 MB")
		}
		data, err := base64.StdEncoding.DecodeString(encoded)
		if err != nil {
			return nil, requestErr("image data must be base64")
		}
		if len(data) > maxImageBytes {
			return nil, requestErr("each image must be at most 5 MB")
		}
		if sniffImage(data) != media {
			return nil, requestErr("an image's content does not match its type " + media)
		}
		images = append(images, decoded{data, media})
	}
	folder := s.attachmentFolder(sid)
	if err := os.MkdirAll(folder, 0o700); err != nil {
		return nil, err
	}
	var saved []Attachment
	for _, img := range images {
		name := model.RandomHex(8) + imageExt[img.media]
		path := filepath.Join(folder, name)
		if err := os.WriteFile(path, img.data, 0o600); err != nil {
			s.DeleteAttachments(saved)
			return nil, err
		}
		saved = append(saved, Attachment{Name: name, Image: players.Image{Path: path, MediaType: img.media}})
	}
	return saved, nil
}

// DeleteAttachments removes stored images (used when their message was refused).
func (s *Store) DeleteAttachments(list []Attachment) {
	for _, a := range list {
		os.Remove(a.Image.Path)
	}
}

// AttachmentPath finds a stored image of a session by name.
func (s *Store) AttachmentPath(sid, name string) (path, media string, err error) {
	if _, err := s.Session(sid); err != nil {
		return "", "", err
	}
	if !attachmentFileName.MatchString(name) {
		return "", "", notFound("Unknown attachment")
	}
	path = filepath.Join(s.attachmentFolder(sid), name)
	info, err := os.Lstat(path)
	if err != nil || !info.Mode().IsRegular() {
		return "", "", notFound("Unknown attachment")
	}
	for m, ext := range imageExt {
		if strings.HasSuffix(name, ext) {
			media = m
		}
	}
	if media == "" {
		return "", "", errors.New("unreachable: unknown attachment extension")
	}
	return path, media, nil
}
