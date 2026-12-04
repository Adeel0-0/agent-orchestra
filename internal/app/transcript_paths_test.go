package app

import (
	"database/sql"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// plantSessionRow writes a session row with a chosen id straight into the
// database, the way a damaged or edited database would hold one.
func plantSessionRow(t *testing.T, s *Store, pid, sid string) {
	t.Helper()
	err := s.tx(func(tx *sql.Tx) error {
		_, err := tx.Exec("INSERT INTO sessions VALUES (?,?,?,?,?,?,?,?,?,?,?,?)",
			sid, pid, "codex", nil, "planted", nil, nil, "idle", 1.0, 1.0, "edit", nil)
		return err
	})
	if err != nil {
		t.Fatal(err)
	}
}

// Rust: copy as a test of the transcript id check (Go: transcript_paths_test.go).
func TestTranscriptSessionIDMustBeAPlainName(t *testing.T) {
	good := []string{"0123456789abcdef0123456789abcdef", "a", "deadbeef"}
	bad := []string{"", ".", "..", "../x", `..\x`, "a/b", `a\b`, "a:b", "ABCDEF", "a.b",
		"a b", "a\x00b", "con", "x\n", "abcdeg"}
	for _, sid := range good {
		if !plainSessionID(sid) {
			t.Errorf("plainSessionID(%q) = false, want true", sid)
		}
	}
	for _, sid := range bad {
		if plainSessionID(sid) {
			t.Errorf("plainSessionID(%q) = true, want false", sid)
		}
	}
}

// A bad id is skipped, not fatal: the store still opens and the session's
// journal is still readable, but nothing is written for it.
func TestStoreStartupSkipsSessionIDThatLeavesTranscriptFolder(t *testing.T) {
	f := newStoreFixture(t)
	pid := f.session().ProjectID
	plantSessionRow(t, f.store, pid, "../escaped")
	f.reopen()
	for _, name := range []string{"escaped.jsonl", "escaped.tmp"} {
		if _, err := os.Lstat(filepath.Join(f.data, name)); err == nil {
			t.Fatalf("%s was written outside the sessions folder", name)
		}
	}
	if _, err := f.store.Session("../escaped"); err != nil {
		t.Fatalf("planted session no longer readable: %v", err)
	}
}

func TestStoreAppendDoesNotFollowHardlinkedTranscript(t *testing.T) {
	f := newStoreFixture(t)
	sid := f.session().ID
	victim := filepath.Join(f.root, "victim.txt")
	if err := os.WriteFile(victim, []byte("keep"), 0o600); err != nil {
		t.Fatal(err)
	}
	path := f.store.TranscriptPath(sid)
	os.Remove(path)
	if err := os.Link(victim, path); err != nil {
		t.Skipf("hard links unavailable: %v", err)
	}
	if _, err := f.store.Append(sid, map[string]any{"type": "text.delta", "text": "x"}, nil); err != nil {
		t.Fatalf("journal write failed: %v", err)
	}
	if data, _ := os.ReadFile(victim); string(data) != "keep" {
		t.Fatalf("mirror append wrote through a hard link: victim = %q", data)
	}
}

func TestStoreAppendDoesNotMirrorOutsideTranscriptFolder(t *testing.T) {
	f := newStoreFixture(t)
	pid := f.session().ProjectID
	plantSessionRow(t, f.store, pid, "../escaped")
	if _, err := f.store.Append("../escaped", map[string]any{"type": "text.delta", "text": "x"}, nil); err != nil {
		t.Fatalf("journal write failed: %v", err)
	}
	if _, err := os.Lstat(filepath.Join(f.data, "escaped.jsonl")); err == nil {
		t.Fatal("transcript mirror was written outside the sessions folder")
	}
}

// symlinkOrSkip plants link -> target, or skips where symlinks need a privilege.
func symlinkOrSkip(t *testing.T, target, link string) {
	t.Helper()
	if err := os.Symlink(target, link); err != nil {
		t.Skip("creating symlinks requires permission on this machine")
	}
}

func TestStoreRepairDoesNotFollowPlantedTempSymlink(t *testing.T) {
	f := newStoreFixture(t)
	sid := f.session().ID
	must[Record](t)(f.store.Append(sid, map[string]any{"type": "text.delta", "text": "durable"}, nil))
	f.store.Close()
	victim := filepath.Join(f.root, "victim.txt")
	if err := os.WriteFile(victim, []byte("keep"), 0o600); err != nil {
		t.Fatal(err)
	}
	symlinkOrSkip(t, victim, filepath.Join(f.data, "sessions", sid+".tmp"))
	path := filepath.Join(f.data, "sessions", sid+".jsonl")
	if err := os.WriteFile(path, []byte("{partial"), 0o600); err != nil {
		t.Fatal(err)
	}
	f.store = openTestStore(t, f.data)
	if data, _ := os.ReadFile(victim); string(data) != "keep" {
		t.Fatalf("repair wrote through the planted temp link: victim = %q", data)
	}
	data, _ := os.ReadFile(path)
	if !strings.Contains(string(data), `"durable"`) {
		t.Fatalf("mirror not repaired: %q", data)
	}
}

func TestStoreAppendDoesNotFollowPlantedTranscriptSymlink(t *testing.T) {
	f := newStoreFixture(t)
	sid := f.session().ID
	victim := filepath.Join(f.root, "victim.txt")
	if err := os.WriteFile(victim, []byte("keep"), 0o600); err != nil {
		t.Fatal(err)
	}
	path := f.store.TranscriptPath(sid)
	os.Remove(path)
	symlinkOrSkip(t, victim, path)
	if _, err := f.store.Append(sid, map[string]any{"type": "text.delta", "text": "x"}, nil); err != nil {
		t.Fatalf("journal write failed: %v", err)
	}
	if data, _ := os.ReadFile(victim); string(data) != "keep" {
		t.Fatalf("mirror append wrote through the planted link: victim = %q", data)
	}
	// The next start replaces the link with a real file rebuilt from the journal.
	f.reopen()
	info, err := os.Lstat(path)
	if err != nil || !info.Mode().IsRegular() {
		t.Fatalf("mirror after restart: %v %v", info, err)
	}
	if data, _ := os.ReadFile(victim); string(data) != "keep" {
		t.Fatalf("restart wrote through the planted link: victim = %q", data)
	}
}

func TestStoreRepairReplacesSymlinkEvenWhenTargetSizeMatches(t *testing.T) {
	f := newStoreFixture(t)
	sid := f.session().ID
	must[Record](t)(f.store.Append(sid, map[string]any{"type": "text.delta", "text": "same"}, nil))
	path := f.store.TranscriptPath(sid)
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	f.store.Close()
	victim := filepath.Join(f.root, "victim.txt")
	if err := os.WriteFile(victim, data, 0o600); err != nil {
		t.Fatal(err)
	}
	os.Remove(path)
	symlinkOrSkip(t, victim, path)
	f.store = openTestStore(t, f.data)
	info, err := os.Lstat(path)
	if err != nil || !info.Mode().IsRegular() {
		t.Fatalf("a symlinked mirror was kept: %v %v", info, err)
	}
}
