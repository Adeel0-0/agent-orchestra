package openrouter

import (
	"context"
	"errors"
	"strings"
	"testing"

	"github.com/Adeel0-0/agent-orchestra/internal/players"
	"github.com/Adeel0-0/agent-orchestra/internal/proctree"
	"github.com/Adeel0-0/agent-orchestra/internal/tools"
)

// unstoppableShell fails every command's cleanup.
type unstoppableShell struct{ runs int }

func (s *unstoppableShell) Run(context.Context, string, any, func(string)) (tools.Result, error) {
	s.runs++
	return tools.Result{}, proctree.ErrUnconfirmed
}

func (s *unstoppableShell) Cleanup() error {
	if s.runs > 0 {
		return proctree.ErrUnconfirmed
	}
	return nil
}

func TestFailedCommandCleanupEndsTheTurnAndIsReported(t *testing.T) {
	client := newScripted(
		calls(call{"run_command", map[string]any{"command": "first"}}, call{"run_command", map[string]any{"command": "second"}}),
		text("the model must not be asked again", nil))
	p := newPlayer(t, t.TempDir(), client, "full")
	if err := p.Cleanup(); err != nil {
		t.Fatalf("before any command: %v", err)
	}
	sh := &unstoppableShell{}
	p.shell = sh

	var events []players.Event
	if err := p.Send(context.Background(), "go", func(e players.Event) { events = append(events, e) }); err != nil {
		t.Fatal(err)
	}
	if sh.runs != 1 {
		t.Fatalf("%d commands ran after the failed cleanup", sh.runs-1)
	}
	last := events[len(events)-1]
	if last.Type != players.TurnCompleted || last.Str("stop_reason") != "error" {
		t.Fatalf("last event %+v", last)
	}
	for _, e := range events {
		if strings.Contains(e.Str("text"), "must not be asked again") {
			t.Fatal("the model kept working after the failed cleanup")
		}
	}
	if err := p.Cleanup(); !errors.Is(err, proctree.ErrUnconfirmed) {
		t.Fatalf("Cleanup = %v", err)
	}
}
