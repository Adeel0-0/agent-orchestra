package app

import (
	"context"
	"strings"
	"testing"
)

func TestSearchSessionsFindsTitlesPromptsAndAssistantText(t *testing.T) {
	root, project := tempLayout(t)
	store := openTestStore(t, root+"/data")
	defer store.Close()
	pid := must[Project](t)(store.AddProject(project)).ID
	title := "Refactor the parser"
	a := must[Session](t)(store.CreateSession(pid, "codex", nil, "edit", title, nil))
	b := must[Session](t)(store.CreateSession(pid, "claude", nil, "edit", nil, nil))
	c := must[Session](t)(store.CreateSession(pid, "claude", nil, "edit", nil, nil))
	for _, ev := range []map[string]any{
		{"type": "message.user", "text": "Why does the login fail on Windows?"},
		// The answer arrives in chunks; a match can span them.
		{"type": "text.delta", "text": "The token cache uses a POSIX pa"},
		{"type": "text.delta", "text": "th separator, so it breaks."},
		{"type": "tool.output", "id": "t1", "chunk": "secret-ish build log mentioning separator"},
	} {
		must[Record](t)(store.Append(b.ID, ev, nil))
	}
	must[Record](t)(store.Append(c.ID, map[string]any{"type": "message.user", "text": "unrelated"}, nil))

	hits := hitsOf(t)(store.SearchSessions(context.Background(), pid, "PARSER"))
	if len(hits) != 1 || hits[0].SessionID != a.ID || hits[0].Where != "title" {
		t.Fatalf("title search %+v", hits)
	}
	hits = hitsOf(t)(store.SearchSessions(context.Background(), pid, "login fail"))
	if len(hits) != 1 || hits[0].SessionID != b.ID || hits[0].Where != "prompt" || !strings.Contains(hits[0].Snippet, "login fail") {
		t.Fatalf("prompt search %+v", hits)
	}
	hits = hitsOf(t)(store.SearchSessions(context.Background(), pid, "posix path separator"))
	if len(hits) != 1 || hits[0].Where != "reply" {
		t.Fatalf("reply search across chunks %+v", hits)
	}
	if hits := hitsOf(t)(store.SearchSessions(context.Background(), pid, "build log")); len(hits) != 0 {
		t.Fatalf("tool output should not be searched: %+v", hits)
	}
	for _, bad := range []string{"", " x ", strings.Repeat("a", 201)} {
		if _, err := store.SearchSessions(context.Background(), pid, bad); err == nil {
			t.Errorf("query %q accepted", bad)
		}
	}
	if _, err := store.SearchSessions(context.Background(), "missing", "parser"); err == nil {
		t.Fatal("unknown project accepted")
	}
}

func hitsOf(t *testing.T) func(SearchResult, error) []SearchHit {
	return func(r SearchResult, err error) []SearchHit {
		t.Helper()
		if err != nil {
			t.Fatal(err)
		}
		return r.Hits
	}
}

func TestSearchIsBoundedSafeAndCancellable(t *testing.T) {
	root, project := tempLayout(t)
	store := openTestStore(t, root+"/data")
	defer store.Close()
	pid := must[Project](t)(store.AddProject(project)).ID
	for i := 0; i < 3; i++ {
		s := must[Session](t)(store.CreateSession(pid, "codex", nil, "edit", nil, nil))
		must[Record](t)(store.Append(s.ID, map[string]any{"type": "text.delta",
			"text": "before \x1b[31mred\u202Eevil\x00 match-me after"}, nil))
	}
	res, err := store.SearchSessions(context.Background(), pid, "match-me")
	if err != nil || len(res.Hits) != 3 || res.Partial {
		t.Fatalf("result %+v err %v", res, err)
	}
	for _, r := range res.Hits[0].Snippet {
		if r < 0x20 || r == 0x202E {
			t.Fatalf("control character %U in snippet %q", r, res.Hits[0].Snippet)
		}
	}
	if _, err := store.SearchSessions(context.Background(), pid, "\xff\xfe"); err == nil {
		t.Fatal("invalid UTF-8 accepted")
	}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if _, err := store.SearchSessions(ctx, pid, "match-me"); err == nil {
		t.Fatal("cancelled search ran")
	}
	old := searchBudget
	searchBudget = 1 // events in total across sessions
	defer func() { searchBudget = old }()
	res, err = store.SearchSessions(context.Background(), pid, "nothing matches this")
	if err != nil || !res.Partial {
		t.Fatalf("over budget: %+v %v", res, err)
	}
}
