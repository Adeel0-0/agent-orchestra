package app

import (
	"context"
	"database/sql"
	"encoding/json"
	"regexp"
	"strings"
	"time"
	"unicode"
	"unicode/utf8"
)

const (
	maxSearchHits  = 50
	snippetContext = 60 // bytes of text kept on each side of a match
	minSearchQuery = 2
	maxSearchQuery = 200
	searchTimeout  = 3 * time.Second
)

// searchBudget caps the events one search reads across all sessions, so a project
// with very long transcripts cannot pin the server; tests lower it.
var searchBudget = 200000

// SearchHit is one session that matches a search, with where and what matched.
type SearchHit struct {
	SessionID string `json:"session_id"`
	Title     string `json:"title"`
	Where     string `json:"where"` // title | prompt | reply
	Snippet   string `json:"snippet"`
}

// SearchResult is the hits, newest sessions first. Partial means the search stopped
// at its time or size budget before looking at every session.
type SearchResult struct {
	Hits    []SearchHit `json:"hits"`
	Partial bool        `json:"partial"`
}

// SearchSessions finds a project's sessions whose title, prompts or assistant replies
// contain q (case-insensitive). Tool output is not searched: it is long, noisy and may
// hold command output the user never read. Cancelling ctx (the browser gave up on the
// request) stops the search between sessions.
func (s *Store) SearchSessions(ctx context.Context, pid, q string) (SearchResult, error) {
	res := SearchResult{Hits: []SearchHit{}}
	q = strings.TrimSpace(q)
	if !utf8.ValidString(q) || len(q) < minSearchQuery || len(q) > maxSearchQuery {
		return res, requestErr("Search text must be 2 to 200 characters")
	}
	sessions, err := s.Sessions(pid)
	if err != nil {
		return res, err
	}
	ctx, cancel := context.WithTimeout(ctx, searchTimeout)
	defer cancel()
	pattern := regexp.MustCompile("(?i)" + regexp.QuoteMeta(q))
	budget := searchBudget
	for _, session := range sessions {
		if len(res.Hits) >= maxSearchHits {
			break
		}
		if err := ctx.Err(); err != nil {
			if ctx.Err() == context.DeadlineExceeded && res.Hits != nil {
				res.Partial = true
				return res, nil
			}
			return res, err
		}
		if pattern.MatchString(session.Title) {
			res.Hits = append(res.Hits, SearchHit{session.ID, session.Title, "title", clean(session.Title)})
			continue
		}
		if budget <= 0 {
			res.Partial = true
			break
		}
		prompts, replies, read, err := s.conversationText(ctx, session.ID, budget)
		if err != nil {
			return res, err
		}
		budget -= read
		if hit, ok := firstMatch(pattern, prompts, session, "prompt"); ok {
			res.Hits = append(res.Hits, hit)
		} else if hit, ok := firstMatch(pattern, replies, session, "reply"); ok {
			res.Hits = append(res.Hits, hit)
		}
	}
	return res, nil
}

func firstMatch(pattern *regexp.Regexp, texts []string, session Session, where string) (SearchHit, bool) {
	for _, text := range texts {
		if loc := pattern.FindStringIndex(text); loc != nil {
			return SearchHit{session.ID, session.Title, where, snippet(text, loc[0], loc[1])}, true
		}
	}
	return SearchHit{}, false
}

// conversationText returns a session's prompts and its assistant replies, one reply per
// turn with its streamed chunks joined, reading at most limit events. Only prompt and
// text events are fetched: stored events start with their type, written Python-style
// (`{"type": "text.delta", ...}`); the compact spelling is accepted too.
func (s *Store) conversationText(ctx context.Context, sid string, limit int) (prompts, replies []string, read int, err error) {
	var reply strings.Builder
	flush := func() {
		if reply.Len() > 0 {
			replies = append(replies, reply.String())
			reply.Reset()
		}
	}
	err = s.query(func(c *sql.Conn) error {
		rows, err := c.QueryContext(ctx, `SELECT payload FROM events WHERE session_id=?
			AND (payload LIKE '{"type": "message.user"%' OR payload LIKE '{"type": "text.delta"%'
			  OR payload LIKE '{"type":"message.user"%' OR payload LIKE '{"type":"text.delta"%')
			ORDER BY seq LIMIT ?`, sid, limit)
		if err != nil {
			return err
		}
		defer rows.Close()
		for rows.Next() {
			read++
			var payload string
			if err := rows.Scan(&payload); err != nil {
				return err
			}
			var ev struct {
				Type string `json:"type"`
				Text string `json:"text"`
			}
			if json.Unmarshal([]byte(payload), &ev) != nil {
				continue
			}
			switch ev.Type {
			case "message.user":
				flush()
				prompts = append(prompts, ev.Text)
			case "text.delta":
				reply.WriteString(ev.Text)
			}
		}
		return rows.Err()
	})
	flush()
	return prompts, replies, read, err
}

// snippet cuts text around [start, end) on character boundaries, on one line.
func snippet(text string, start, end int) string {
	from, to := start-snippetContext, end+snippetContext
	if from < 0 {
		from = 0
	}
	if to > len(text) {
		to = len(text)
	}
	for from > 0 && !utf8.RuneStart(text[from]) {
		from--
	}
	for to < len(text) && !utf8.RuneStart(text[to]) {
		to++
	}
	out := clean(text[from:to])
	if from > 0 {
		out = "…" + out
	}
	if to < len(text) {
		out += "…"
	}
	return out
}

// clean puts text on one line and removes control and bidirectional formatting
// characters, which could otherwise hide or visually reorder a snippet.
func clean(text string) string {
	text = strings.Map(func(r rune) rune {
		if unicode.IsControl(r) || unicode.Is(unicode.Bidi_Control, r) {
			return ' '
		}
		return r
	}, text)
	return strings.Join(strings.Fields(text), " ")
}
