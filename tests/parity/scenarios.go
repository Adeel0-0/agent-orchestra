package parity

// Fixed times for seeded files: long ago, and in the year 2100.
const (
	past   = "1000000000.5"
	future = "4102444800"
)

func seededLock(agent, expires string) string {
	return `{"task_id": "OLD-1", "agent_id": ` + agent + `, "scope": "seeded", "claimed_at": ` + past +
		`, "expires_at": ` + expires + `, "pid": 1}`
}

func lockFile(text string) map[string]string {
	return map[string]string{".orchestra/writer.lock": text}
}

func configFile(text string) map[string]string { return map[string]string{"orchestra.json": text} }

// emits runs `emit` once for each payload.
func emits(payloads ...string) [][]string {
	var steps [][]string
	for _, p := range payloads {
		steps = append(steps, []string{"emit", "TASK_PROGRESS", p, "--agent", "codex"})
	}
	return steps
}

// takeover shows how a program treats the lock it finds: status, then another agent
// claims and releases.
var takeover = [][]string{
	{"status"},
	{"status", "--json"},
	{"claim", "NEW-1", "--agent", "claude"},
	{"release", "--agent", "claude"},
	{"status", "--json"},
}

// Scenarios covers the coordination commands that finish on their own and are safe to
// run anywhere. README.md lists what is not covered yet.
func Scenarios() []Scenario {
	return []Scenario{
		// ---- the normal flow
		{Name: "claim and release", Steps: [][]string{
			{"status"},
			{"claim", "TASK-1", "--agent", "codex", "--scope", "internal/bus"},
			{"status"},
			{"status", "--json"},
			{"claim", "TASK-2", "--agent", "claude"},
			{"release", "--agent", "claude"},
			{"claim", "TASK-1b", "--agent", "codex"}, // the same agent refreshes its lease
			{"release", "--agent", "codex", "--summary", "all done"},
			{"status", "--json"},
		}},
		{Name: "release statuses", Steps: [][]string{
			{"claim", "A"}, {"release", "--agent", "agent", "--status", "paused"},
			{"claim", "B"}, {"release", "--status", "failed", "--summary", "tests failed"},
			{"release"}, // nothing is held
			{"release", "--agent", "nobody"},
		}},
		{Name: "force", Steps: [][]string{
			{"claim", "A", "--agent", "one"},
			{"claim", "B", "--agent", "two", "--force"},
			{"release", "--agent", "one", "--force"},
			{"status", "--json"},
		}},
		{Name: "lease lengths", Steps: [][]string{
			{"claim", "A", "--agent", "one", "--lease", "60"},
			{"claim", "A", "--agent", "one", "--lease=7200"},
			{"claim", "A", "--agent", "one", "--lease", "0"}, // expires at once
			{"claim", "B", "--agent", "two"},
			{"claim", "B", "--agent", "two", "--lease", "-5"},
		}},

		// ---- locks written by someone else, or damaged
		{Name: "expired lock", Files: lockFile(seededLock(`"codex"`, past)), Steps: takeover},
		{Name: "active lock", Files: lockFile(seededLock(`"codex"`, future)), Steps: takeover},
		{Name: "active lock of the same agent", Files: lockFile(seededLock(`"claude"`, future)), Steps: takeover},
		{Name: "numeric agent id", Files: lockFile(seededLock(`7`, future)), Steps: takeover},
		{Name: "expiry is text", Files: lockFile(seededLock(`"codex"`, `"`+future+`"`)), Steps: takeover},
		{Name: "expiry is null", Files: lockFile(seededLock(`"codex"`, `null`)), Steps: takeover},
		{Name: "lock without fields", Files: lockFile(`{}`), Steps: takeover},
		{Name: "lock is a list", Files: lockFile(`[1, 2]`), Steps: takeover},
		{Name: "lock is cut off", Files: lockFile(`{"task_id": "OLD`), Steps: takeover},
		{Name: "lock is empty", Files: lockFile(``), Steps: takeover},
		{Name: "lock has extra and repeated keys", Files: lockFile(`{"agent_id": "first", "agent_id": "claude",
			"expires_at": ` + future + `, "note": "keep <me> & é"}`), Steps: takeover},

		// ---- JSON details that two languages easily write differently
		{Name: "text in payloads", Steps: emits(
			`{"text": "café é 日本 🎉"}`, `{"html": "<b>&amp;</b> 'q' \"dq\""}`,
			`{"separators": "a,b:c", "slash": "a/b\\c", "escaped quote": "\\\","}`,
			`{"control": "\u0000\u0001\b\f\n\r\t\u001f\u007f"}`, `{"lines": "  "}`,
			`{"lone surrogate": "\ud83c"}`, `{"escaped": "caf\u00e9 \u65e5\u672c"}`, `{"escaped lines": "\u2028\u2029"}`, `{"escaped pair": "\ud83c\udf89"}`, `{"escaped mixed case": "\u00E9\u00e9"}`, `{"\u00e9scaped key": "\u002f\/"}`, `{"emoji pair": "🎉"}`, `{"é key": 1, "": 2}`)},
		{Name: "numbers in payloads", Steps: emits(
			`{"n": 1}`, `{"n": 1.0}`, `{"n": -0.0}`, `{"n": 1.50}`, `{"n": 0.1}`, `{"n": 1e3}`,
			`{"n": 1e20}`, `{"n": 1e21}`, `{"n": 1e-6}`, `{"n": 1e-7}`, `{"n": 9007199254740993}`,
			`{"n": 1.7976931348623157e308}`, `{"n": 1e999}`)},
		{Name: "structure in payloads", Steps: emits(
			`{"b": 1, "a": 2, "B": 3, "_": 4}`, `{"a": 1, "a": 2}`, `{"empty": {}, "list": [], "null": null}`,
			`{"nested": {"z": [1, {"y": true, "x": false}]}}`, ` { "space" : [ 1 , 2 ] } `, `{}`, ``)},
		{Name: "refused payloads", Steps: emits(`[1]`, `"text"`, `null`, `5`, `{bad}`, `{"a": 1,}`, `{"a": 1} x`, `{"a"`)},
		{Name: "event types", Steps: [][]string{
			{"emit", "HANDOFF_REQUEST"}, {"emit", "SOMETHING_NEW", `{"a": 1}`}, {"emit", "task_progress"},
			{"emit", "CUSTOM_EVENT", `{}`, "--agent", "日本 <agent>"}, {"status"}, {"status", "--json"},
		}},

		// ---- event logs written by someone else, or damaged
		{Name: "latest event comes from the log", Files: map[string]string{
			".orchestra/latest_event.json": `{"event_id": "cut off`,
			".orchestra/events.jsonl": `{"event_id": "a", "event_type": "AGENT_CLAIM", "source_agent": "one", "payload": {}, "timestamp": ` + past + "}\r\n" +
				"not json\n\n[1]\n" + `{"event_id": "bad payload", "payload": [1], "timestamp": 5}` + "\n" +
				`{"event_id": "b", "event_type": "FROM_THE_FUTURE", "source_agent": 12.5, "payload": {"k": 1.0}, "timestamp": "` + past + `", "extra": true}` + "\n" +
				`{"event_id": "no newline", "event_type": "EMERGENCY_STOP", "timestamp": 1}`,
		}, Steps: [][]string{{"status"}, {"status", "--json"}, {"emit", "RESUME_WORK"}, {"status", "--json"}}},
		{Name: "latest event has odd fields", Files: map[string]string{
			".orchestra/latest_event.json": `{"event_id": null, "source_agent": true, "event_type": 3, "timestamp": true, "payload": {"b": 1e21, "a": "é"}}`,
		}, Steps: [][]string{{"status"}, {"status", "--json"}}},

		// ---- configuration
		{Name: "init", Steps: [][]string{{"init"}, {"init"}, {"init", "--force"}, {"status", "--json"}}},
		{Name: "init never overwrites", Files: configFile(`{"mine": true}`), Steps: [][]string{{"init"}, {"status"}}},
		{Name: "other folder", Files: configFile(`{"orchestra_dir": "coord", "workspace_root": "sub/../sub", "unknown": {"a": 1}}`),
			Steps: [][]string{{"claim", "A"}, {"status", "--json"}}},
		{Name: "config key case and repeats", Files: configFile(`{"Orchestra_Dir": "first", "ORCHESTRA_DIR": "second", "git": null, "watch_paths": null}`),
			Steps: [][]string{{"claim", "A"}, {"status"}}},
		{Name: "config in the orchestra folder", Files: map[string]string{".orchestra/config.json": `{"orchestra_dir": "elsewhere"}`},
			Steps: [][]string{{"claim", "A"}}},
		{Name: "config order", Files: map[string]string{"orchestra.json": `{"orchestra_dir": "used"}`,
			"orchestra.yaml": "orchestra_dir: ignored\n", ".orchestra/config.json": `{"orchestra_dir": "ignored"}`}, Steps: [][]string{{"claim", "A"}}},
		{Name: "yaml config", Files: map[string]string{"orchestra.yaml": "orchestra_dir: x\n"}, Steps: [][]string{{"status"}}},
		{Name: "config is a list", Files: configFile(`[]`), Steps: [][]string{{"status"}, {"claim", "A"}}},
		{Name: "config is cut off", Files: configFile(`{"git": {`), Steps: [][]string{{"status"}}},
		{Name: "config has the wrong type", Files: configFile(`{"debounce_ms": "soon"}`), Steps: [][]string{{"status"}}},

		// ---- arguments
		{Name: "usage errors", Steps: [][]string{
			{"claim"}, {"claim", "A", "B", "C"}, {"claim", "A", "--lease", "soon"}, {"claim", "A", "--lease"},
			{"claim", "A", "--nope"}, {"release", "--status", "done"}, {"release", "extra"}, {"status", "extra"},
			{"emit"}, {"emit", "A", "{}", "C"}, {"init", "--force=yes"}, {"status", "--js"},
		}},
		{Name: "argument forms", Steps: [][]string{
			{"claim", "--agent=a=b", "T-1"}, {"release", "--agent", "a=b", "--summary="},
			{"claim", "--", "--task"}, {"release", "--agent", ""}, {"claim", "é 日本", "--scope", "a b"},
			{"status", "--help"}, {"claim", "-h"},
		}},

		// ---- Git
		{Name: "clean repository", Git: true, Files: map[string]string{".gitignore": ".orchestra/\n", "a.txt": "a\n"},
			Steps: [][]string{{"status"}, {"status", "--json"}}},
		{Name: "changed repository", Git: true, Files: map[string]string{"a.txt": "a\n"},
			Steps: [][]string{{"init"}, {"claim", "A"}, {"status"}, {"status", "--json"}}},
		// A complete release records the work it hands off ("snapshot": HEAD and the tree
		// that would be committed); the other statuses don't. init leaves a new file, so the
		// tree isn't HEAD's. The runtime folder isn't ignored, and must not be in the tree.
		{Name: "handoff in a repository", Git: true, Files: map[string]string{"a.txt": "a\n"},
			Steps: [][]string{{"init"},
				{"claim", "A"}, {"release", "--status", "complete"},
				{"claim", "B"}, {"release", "--status", "paused"},
				{"claim", "C", "--agent", "codex"}, {"release", "--agent", "claude", "--status", "complete"},
				{"release", "--agent", "codex", "--status", "complete"}, {"status", "--json"}}},
		// Tracked files in the runtime folder count, wherever that folder is.
		{Name: "handoff with a tracked runtime folder", Git: true, Files: map[string]string{
			"orchestra.json": `{"orchestra_dir": "coord/run"}`, "coord/run/notes.txt": "n\n", "a.txt": "a\n"},
			Steps: [][]string{{"claim", "A"}, {"release", "--status", "complete"}, {"status", "--json"}}},
	}
}
