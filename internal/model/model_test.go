package model

import (
	"math"
	"regexp"
	"testing"
	"time"
)

// These tests pin down what Go does today, quirks included, so the Rust port can be
// checked against them. A surprising expectation is a quirk to copy, not a bug to fix
// here: fix bugs in a separate change.

func TestParseEventTypeKeepsOnlyKnownTypes(t *testing.T) {
	known := []EventType{AgentClaim, AgentHeartbeat, TaskProgress, HandoffRequest, ReviewRequest,
		ReviewVerdict, VerificationStarted, VerificationResult, GitCommitted, GitSynced, GitSyncFailed,
		CIUpdate, EmergencyStop, ResumeWork, CustomEvent}
	for _, typ := range known {
		if got := ParseEventType(string(typ)); got != typ {
			t.Errorf("%s became %s", typ, got)
		}
	}
	if len(knownEventTypes) != len(known) {
		t.Errorf("%d known types, the test lists %d", len(knownEventTypes), len(known))
	}
	// Exact match only: case, spaces and new names all become CUSTOM_EVENT.
	for _, s := range []string{"", "agent_claim", "AGENT_CLAIM ", " AGENT_CLAIM", "SOMETHING_NEW", "3"} {
		if got := ParseEventType(s); got != CustomEvent {
			t.Errorf("%q became %s", s, got)
		}
	}
}

func TestStateValuesAreTheOnDiskStrings(t *testing.T) {
	want := map[State]string{IdleClean: "IDLE_CLEAN", WriterActive: "WRITER_ACTIVE",
		ReadyNeedsVerify: "READY_NEEDS_VERIFY", Verifying: "VERIFYING", ReadyVerified: "READY_VERIFIED",
		Syncing: "SYNCING", CIMonitoring: "CI_MONITORING", PausedCheckpoint: "PAUSED_CHECKPOINT", Error: "ERROR"}
	for state, text := range want {
		if string(state) != text {
			t.Errorf("%q, want %q", state, text)
		}
	}
}

func TestEventIDsAndRandomHex(t *testing.T) {
	id := regexp.MustCompile(`^evt_[0-9a-f]{12}$`)
	seen := map[string]bool{}
	for i := 0; i < 1000; i++ {
		e := NewEventID()
		if !id.MatchString(e) || seen[e] {
			t.Fatalf("event id %q (repeated: %v)", e, seen[e])
		}
		seen[e] = true
	}
	for _, n := range []int{0, 1, 3, 16} {
		if got := RandomHex(n); len(got) != 2*n || !regexp.MustCompile(`^[0-9a-f]*$`).MatchString(got) {
			t.Errorf("RandomHex(%d) = %q", n, got)
		}
	}
}

func TestNowIsUnixSecondsWithAFraction(t *testing.T) {
	before := float64(time.Now().Unix())
	now := Now()
	after := float64(time.Now().Unix()) + 1
	if now < before || now > after {
		t.Fatalf("Now() = %f, want between %f and %f", now, before, after)
	}
	// Whole seconds would also fall in that range. A fraction shows up within a few
	// tries unless the clock ticks only once a second.
	for i := 0; i < 100; i++ {
		if now := Now(); now != math.Trunc(now) {
			return
		}
		time.Sleep(time.Millisecond)
	}
	t.Fatal("Now() returned whole seconds every time")
}

func TestParseEventDefaultsAndErrors(t *testing.T) {
	cases := []struct {
		name, line string
		want       AgentEvent // Timestamp -1 means "now"
		err        bool
	}{
		{"complete", `{"event_id": "e1", "event_type": "AGENT_CLAIM", "source_agent": "codex", "payload": {"a": 1}, "timestamp": 5.5}`,
			AgentEvent{EventID: "e1", EventType: AgentClaim, SourceAgent: "codex", Payload: map[string]any{"a": 1.0}, Timestamp: 5.5}, false},
		{"missing fields", `{}`,
			AgentEvent{EventID: "", EventType: CustomEvent, SourceAgent: "unknown", Payload: map[string]any{}, Timestamp: -1}, false},
		{"unknown type, extra keys", `{"event_type": "FROM_THE_FUTURE", "extra": true, "timestamp": 1}`,
			AgentEvent{EventType: CustomEvent, SourceAgent: "unknown", Payload: map[string]any{}, Timestamp: 1}, false},
		{"values that are not strings", `{"event_id": null, "event_type": 3, "source_agent": 12.5, "timestamp": true}`,
			AgentEvent{EventID: "None", EventType: CustomEvent, SourceAgent: "12.5", Payload: map[string]any{}, Timestamp: 1}, false},
		{"timestamp as text", `{"timestamp": "1000000000.5"}`,
			AgentEvent{EventType: CustomEvent, SourceAgent: "unknown", Payload: map[string]any{}, Timestamp: 1000000000.5}, false},
		{"timestamp false", `{"timestamp": false}`,
			AgentEvent{EventType: CustomEvent, SourceAgent: "unknown", Payload: map[string]any{}, Timestamp: 0}, false},
		{"empty payload", `{"payload": {}}`,
			AgentEvent{EventType: CustomEvent, SourceAgent: "unknown", Payload: map[string]any{}, Timestamp: -1}, false},
		{"payload null", `{"payload": null}`, AgentEvent{}, true},
		{"payload is a list", `{"payload": [1]}`, AgentEvent{}, true},
		{"payload is text", `{"payload": "x"}`, AgentEvent{}, true},
		{"timestamp null", `{"timestamp": null}`, AgentEvent{}, true},
		{"timestamp is bad text", `{"timestamp": "soon"}`, AgentEvent{}, true},
		{"timestamp is an object", `{"timestamp": {}}`, AgentEvent{}, true},
		{"not an object", `[1]`, AgentEvent{}, true},
		{"null", `null`, AgentEvent{}, true},
		{"not JSON", `not json`, AgentEvent{}, true},
		{"cut off", `{"event_id": "e`, AgentEvent{}, true},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			before := Now()
			got, err := ParseEvent([]byte(c.line))
			after := Now()
			if (err != nil) != c.err {
				t.Fatalf("err = %v, want error: %v", err, c.err)
			}
			if c.err {
				return
			}
			if c.want.Timestamp == -1 {
				if got.Timestamp < before || got.Timestamp > after {
					t.Fatalf("timestamp %f is not now", got.Timestamp)
				}
				got.Timestamp, c.want.Timestamp = 0, 0
			}
			if got.EventID != c.want.EventID || got.EventType != c.want.EventType ||
				got.SourceAgent != c.want.SourceAgent || got.Timestamp != c.want.Timestamp ||
				len(got.Payload) != len(c.want.Payload) {
				t.Fatalf("got %+v\nwant %+v", got, c.want)
			}
			for k, v := range c.want.Payload {
				if got.Payload[k] != v {
					t.Fatalf("payload %v, want %v", got.Payload, c.want.Payload)
				}
			}
		})
	}
}

func TestHandoffFromDictDefaults(t *testing.T) {
	h := HandoffFromDict(map[string]any{})
	if h.TaskID != "" || h.AgentID != "" || h.Status != "unknown" || h.Summary != "" ||
		h.ChangedFiles != nil || len(h.TestResults) != 0 || h.TestResults == nil {
		t.Fatalf("defaults %+v", h)
	}
	if now := Now(); h.Timestamp > now || h.Timestamp < now-5 {
		t.Fatalf("timestamp %f is not now", h.Timestamp)
	}

	h = HandoffFromDict(map[string]any{"task_id": "T-1", "agent_id": "codex", "status": "complete",
		"summary": "done", "changed_files": []any{"a.go", 3.0}, "test_results": map[string]any{"ok": true},
		"timestamp": "12.5"})
	if h.TaskID != "T-1" || h.AgentID != "codex" || h.Status != "complete" || h.Summary != "done" ||
		len(h.ChangedFiles) != 2 || h.TestResults["ok"] != true || h.Timestamp != 12.5 {
		t.Fatalf("full %+v", h)
	}

	// Values of the wrong type: text fields are shown as text, the rest is left out.
	h = HandoffFromDict(map[string]any{"status": nil, "task_id": 7.0, "changed_files": "a.go",
		"test_results": []any{1.0}, "timestamp": "soon"})
	if h.Status != "None" || h.TaskID != "7" || h.ChangedFiles != nil || len(h.TestResults) != 0 {
		t.Fatalf("wrong types %+v", h)
	}
	if now := Now(); h.Timestamp > now || h.Timestamp < now-5 {
		t.Fatalf("a bad timestamp should mean now, got %f", h.Timestamp)
	}
}

func TestPyStrFormatsLikePython(t *testing.T) {
	data := map[string]any{
		"nil": nil, "text": "a b", "empty": "", "true": true, "false": false,
		"int": 7.0, "negative": -7.0, "zero": 0.0, "negative zero": math.Copysign(0, -1),
		"fraction": 1.5, "small": 1e-7, "large int": 1e15, "at the limit": 1e16, "huge": 1e21,
		"list": []any{1.0, "a"}, "object": map[string]any{"b": 1.0, "a": "<&>"},
	}
	// A float with no fractional part, below 1e16, is shown as an integer, and -0.0 as
	// "0": Go can't tell a JSON integer from a float. Python would print "7.0" and
	// "-0.0". Copy Go.
	want := map[string]string{
		"nil": "None", "text": "a b", "empty": "", "true": "True", "false": "False",
		"int": "7", "negative": "-7", "zero": "0", "negative zero": "0",
		"fraction": "1.5", "small": "1e-07", "large int": "1000000000000000", "at the limit": "1e+16", "huge": "1e+21",
		// Go's compact JSON, with HTML characters escaped. Python would print a dict.
		"list": `[1,"a"]`, "object": `{"a":"\u003c\u0026\u003e","b":1}`,
	}
	for key, w := range want {
		if got := PyStr(data, key, "DEFAULT"); got != w {
			t.Errorf("%s: %q, want %q", key, got, w)
		}
	}
	if got := PyStr(data, "missing", "DEFAULT"); got != "DEFAULT" {
		t.Errorf("missing key: %q", got)
	}
	if got := PyStr(nil, "missing", "x"); got != "x" {
		t.Errorf("nil map: %q", got)
	}
}

func TestPyFloatAndLockExpiry(t *testing.T) {
	good := map[any]float64{2.5: 2.5, "2.5": 2.5, "1e3": 1000, "-1": -1, true: 1, false: 0}
	for v, want := range good {
		if got, err := PyFloat(v); err != nil || got != want {
			t.Errorf("PyFloat(%#v) = %v, %v", v, got, err)
		}
	}
	// Python's float() accepts surrounding spaces; Go does not. Copy Go.
	for _, v := range []any{nil, "", " 1", "soon", []any{}, map[string]any{}} {
		if _, err := PyFloat(v); err == nil {
			t.Errorf("PyFloat(%#v) succeeded", v)
		}
	}
	if got, err := PyFloat("inf"); err != nil || !math.IsInf(got, 1) {
		t.Errorf(`PyFloat("inf") = %v, %v`, got, err)
	}

	cases := []struct {
		lock map[string]any
		want float64
	}{
		{nil, 0}, {map[string]any{}, 0}, {map[string]any{"expires_at": 12.5}, 12.5},
		{map[string]any{"expires_at": "12.5"}, 12.5}, {map[string]any{"expires_at": nil}, 0},
		{map[string]any{"expires_at": "soon"}, 0}, {map[string]any{"expires_at": true}, 1},
	}
	for _, c := range cases {
		if got := LockExpiresAt(c.lock); got != c.want {
			t.Errorf("LockExpiresAt(%v) = %v, want %v", c.lock, got, c.want)
		}
	}
}
