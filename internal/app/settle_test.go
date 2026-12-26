package app

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"net/http/httptest"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/players"
)

// The page lets the user go on as soon as it hears that the turn ended, which is a moment
// before the server is done with it.

// announcedTurn starts a turn that changes a file, and returns once its end was announced. The
// agent is then still cleaning up, until cleaned is closed.
func announcedTurn(t *testing.T, f *reviewFixture) (Session, chan struct{}) {
	t.Helper()
	session := f.isolated()
	cleaned := make(chan struct{})
	player := &seeingPlayer{controlledPlayer: newControlledPlayer()}
	player.onCleanup = func() error { <-cleaned; return nil }
	player.proceed.Set()
	f.manager.factory = func(Session, string) (players.Player, error) { return player, nil }
	writeFile(t, filepath.Join(*session.Worktree, "greeting.txt"), "changed\n")
	if err := f.manager.Start(session.ID, "go"); err != nil {
		t.Fatal(err)
	}
	deadline := time.Now().Add(5 * time.Second)
	for !strings.Contains(strings.Join(f.eventTypes(session.ID), " "), players.TurnCompleted) {
		if time.Now().After(deadline) {
			t.Fatal("the turn did not end")
		}
		time.Sleep(2 * time.Millisecond)
	}
	if !f.manager.Busy(session.ID) {
		t.Fatal("the turn is already over")
	}
	return session, cleaned
}

func TestACommitRightAfterTheEndOfATurnWaitsForIt(t *testing.T) {
	f := newReviewFixture(t)
	session, cleaned := announcedTurn(t, f)
	time.AfterFunc(200*time.Millisecond, func() { close(cleaned) })
	if _, err := f.manager.Commit(session.ID, "right away"); err != nil {
		t.Fatal(err)
	}
	if subject := gitT(t, *session.Worktree, "log", "-1", "--format=%s"); subject != "right away" {
		t.Fatalf("last commit %q", subject)
	}
}

func TestAMessageRightAfterTheEndOfATurnWaitsForIt(t *testing.T) {
	f := newReviewFixture(t)
	session, cleaned := announcedTurn(t, f)
	time.AfterFunc(200*time.Millisecond, func() { close(cleaned) })
	if err := f.manager.Start(session.ID, "next"); err != nil {
		t.Fatal(err)
	}
	f.manager.Wait(session.ID)
}

// Images are refused early, before they are stored, so that check has to wait too.
func TestAnImageRightAfterTheEndOfATurnWaitsForIt(t *testing.T) {
	f := newReviewFixture(t)
	session, cleaned := announcedTurn(t, f)
	time.AfterFunc(200*time.Millisecond, func() { close(cleaned) })
	a := &App{Manager: f.manager, Store: f.store}
	body, err := json.Marshal(map[string]any{"prompt": "look", "images": []any{pngInput()}})
	if err != nil {
		t.Fatal(err)
	}
	r := httptest.NewRequest("POST", "/api/sessions/"+session.ID+"/messages", bytes.NewReader(body))
	r.Header.Set("Content-Type", "application/json")
	w := httptest.NewRecorder()
	if err := a.messages(w, r, session.ID); err != nil {
		t.Fatal(err)
	}
	f.manager.Wait(session.ID)
}

// An agent that takes too long to stop is reported as before.
func TestACommitDoesNotWaitForEver(t *testing.T) {
	f := newReviewFixture(t)
	f.manager.settleLimit = 20 * time.Millisecond
	session, cleaned := announcedTurn(t, f)
	defer f.manager.Wait(session.ID)
	defer close(cleaned)
	if _, err := f.manager.Commit(session.ID, "too early"); !isConflict(err) {
		t.Fatalf("got %v, want a conflict", err)
	}
}

// A turn that is really running is refused at once.
func TestACommitDuringATurnIsRefusedAtOnce(t *testing.T) {
	f := newReviewFixture(t)
	session := f.isolated()
	if err := f.manager.Start(session.ID, "go"); err != nil {
		t.Fatal(err)
	}
	defer f.finishTurn(session.ID)
	began := time.Now()
	if _, err := f.manager.Commit(session.ID, "too early"); !isConflict(err) {
		t.Fatalf("got %v, want a conflict", err)
	}
	if took := time.Since(began); took > settleLimit/2 {
		t.Fatalf("refused only after %v", took)
	}
}

// A turn sent by hand can end between a run's first look and the start of its own turn. Its
// answer and its end are not the run's.
func TestARunIgnoresTheEndOfTheTurnBeforeItsOwn(t *testing.T) {
	f := newReviewFixture(t)
	session := f.isolated()
	player := newControlledPlayer()
	player.proceed.Set()
	f.manager.factory = func(Session, string) (players.Player, error) { return player, nil }
	type outcome struct {
		res turnResult
		err error
	}
	done := make(chan outcome, 1)
	f.manager.startMu.Lock() // the run can look, but not start
	go func() {
		res, err := f.manager.runTurn(context.Background(), session.ID, "from the run", false)
		done <- outcome{res, err}
	}()
	eventually(t, "the run follows the session", func() bool {
		f.manager.mu.Lock()
		defer f.manager.mu.Unlock()
		return len(f.manager.subs[session.ID]) > 0
	})
	for _, event := range []map[string]any{
		{"type": "message.user", "text": "by hand"},
		{"type": players.TextDelta, "text": "not the run's answer"},
		{"type": players.TurnCompleted, "stop_reason": "error"},
	} {
		if _, err := f.manager.Publish(session.ID, event); err != nil {
			t.Error(err)
		}
	}
	if err := f.store.EndTurn(session.ID, "idle", true); err != nil {
		t.Error(err)
	}
	f.manager.startMu.Unlock()
	got := <-done
	if got.err != nil || got.res.stop != "end_turn" || got.res.text != "firstlast" {
		t.Fatalf("got %+v, %v", got.res, got.err)
	}
}

// A run cancelled while it waits for the turn before its own starts no agent.
func TestARunCancelledWhileItWaitsStartsNothing(t *testing.T) {
	f := newReviewFixture(t)
	session, cleaned := announcedTurn(t, f)
	ctx, cancel := context.WithCancel(context.Background())
	time.AfterFunc(100*time.Millisecond, func() { cancel(); close(cleaned) })
	if _, err := f.manager.runTurn(ctx, session.ID, "from the run", false); !errors.Is(err, context.Canceled) {
		t.Fatalf("got %v", err)
	}
	sent := 0
	for _, kind := range f.eventTypes(session.ID) {
		if kind == "message.user" {
			sent++
		}
	}
	if sent != 1 {
		t.Fatalf("%d messages were sent, want only the first", sent)
	}
}
