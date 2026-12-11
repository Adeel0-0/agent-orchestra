package parity

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
	"sync"
	"testing"
	"time"
)

// Player tools run the agent CLI players with the real code of one language (see
// playertool/main.go and crates/orchestra/examples/player_tool.rs). Set these to the
// full paths of two tools to compare them. Without them, the Go tool is compared with
// itself. The fake agent CLIs are always copies of the Go tool built here, so both
// tools talk to the same fakes.
const (
	referencePlayersEnv = "PARITY_REFERENCE_PLAYERS"
	candidatePlayersEnv = "PARITY_CANDIDATE_PLAYERS"
)

// playerToolLimit is the longest one tool run may take; a cancelled app-server turn
// waits 2 seconds before the server is killed.
const playerToolLimit = 60 * time.Second

var playerToolOnce struct {
	sync.Once
	dir, path string
	err       error
}

// builtPlayerTool is the Go tool built from this tree.
func builtPlayerTool(t *testing.T) string {
	t.Helper()
	playerToolOnce.Do(func() {
		playerToolOnce.dir, playerToolOnce.err = os.MkdirTemp("", "parity-playertool")
		if playerToolOnce.err != nil {
			return
		}
		playerToolOnce.path = filepath.Join(playerToolOnce.dir, exeName("playertool"))
		cmd := exec.Command("go", "build", "-p", "2", "-o", playerToolOnce.path, "./tests/parity/playertool")
		cmd.Dir = filepath.Join("..", "..")
		if text, err := cmd.CombinedOutput(); err != nil {
			playerToolOnce.err = fmt.Errorf("go build playertool: %w\n%s", err, text)
		}
	})
	if playerToolOnce.err != nil {
		t.Fatal(playerToolOnce.err)
	}
	return playerToolOnce.path
}

func playerTool(t *testing.T, env string) string {
	t.Helper()
	if path := os.Getenv(env); path != "" {
		if !filepath.IsAbs(path) {
			t.Fatalf("%s must be a full path, got %q", env, path)
		}
		return path
	}
	return builtPlayerTool(t)
}

// fakeCLIs makes a folder with copies of the Go tool named claude, codex and agy.
func fakeCLIs(t *testing.T) string {
	t.Helper()
	data, err := os.ReadFile(builtPlayerTool(t))
	if err != nil {
		t.Fatal(err)
	}
	dir := t.TempDir()
	for _, name := range []string{"claude", "codex", "agy"} {
		if err := os.WriteFile(filepath.Join(dir, exeName(name)), data, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	return dir
}

// nonce is the random part of the app-server player's approval ids.
var nonce = regexp.MustCompile(`codex-[0-9a-f]{8}-`)

// runPlayerTool runs one tool and returns its stdout with the approval nonce replaced.
func runPlayerTool(t *testing.T, program, dir string, env []string, args ...string) string {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), playerToolLimit)
	defer cancel()
	cmd := exec.CommandContext(ctx, program, args...)
	cmd.Dir = dir
	cmd.Env = env
	var stderr strings.Builder
	cmd.Stderr = &stderr
	out, err := cmd.Output()
	if err != nil {
		t.Fatalf("%s %q: %v\nstdout: %s\nstderr: %s", filepath.Base(program), args, err, out, stderr.String())
	}
	return nonce.ReplaceAllString(strings.ReplaceAll(string(out), "\r\n", "\n"), "codex-NONCE-")
}

func playerFixtures(t *testing.T) []string {
	t.Helper()
	paths, err := filepath.Glob(filepath.Join("..", "..", "internal", "players", "testdata", "*.jsonl"))
	if err != nil || len(paths) == 0 {
		t.Fatalf("no recordings: %v", err)
	}
	for i, p := range paths {
		abs, err := filepath.Abs(p)
		if err != nil {
			t.Fatal(err)
		}
		paths[i] = abs
	}
	return paths
}

// Every recorded run through every mapper, ending well and badly.
func TestPlayersMapRecordings(t *testing.T) {
	ref, cand := playerTool(t, referencePlayersEnv), playerTool(t, candidatePlayersEnv)
	cwd := `C:\project`
	if os.PathSeparator == '/' {
		cwd = "/project"
	}
	dir := t.TempDir()
	for _, fixture := range playerFixtures(t) {
		for _, player := range []string{"claude", "codex", "antigravity"} {
			for _, end := range [][2]string{{"0", ""}, {"1", "warn: a\n\n  boom  \n"}, {"-1", "x"}} {
				args := []string{"map", player, fixture, cwd, end[0], end[1]}
				want := runPlayerTool(t, ref, dir, nil, args...)
				got := runPlayerTool(t, cand, dir, nil, args...)
				if got != want {
					t.Errorf("%s %s exit %s:\n got %s\nwant %s", player, filepath.Base(fixture), end[0], got, want)
				}
			}
		}
	}
}

// playerTurn is one turn run against the fake CLIs.
type playerTurn struct {
	name string
	args []string // after "turn"
	env  []string
	// noFakes runs with an empty PATH folder: the CLI is not installed.
	noFakes bool
}

func playerTurns(fixture func(string) string, cwd string) []playerTurn {
	return []playerTurn{
		{name: "claude", args: []string{"claude", "edit", "m1", "", cwd},
			env: []string{"PLAYER_FIXTURE=" + fixture("claude_tool.jsonl")}},
		{name: "claude resume read-only", args: []string{"claude", "read-only", "", "779a99ae-8bc5", cwd},
			env: []string{"PLAYER_FIXTURE=" + fixture("claude_tool.jsonl"), "PLAYER_EXIT=1"}},
		{name: "codex exec", args: []string{"codex", "read-only", "gpt-5", "", cwd},
			env: []string{"ORCHESTRA_CODEX_TRANSPORT=exec", "PLAYER_FIXTURE=" + fixture("codex_edit.jsonl")}},
		{name: "codex exec resume", args: []string{"codex", "full", "", "abc", cwd},
			env: []string{"ORCHESTRA_CODEX_TRANSPORT=exec", "PLAYER_FIXTURE=" + fixture("codex_error.jsonl"), "PLAYER_EXIT=1"}},
		{name: "codex exec cancel", args: []string{"codex", "edit", "", "", cwd, "cancel"},
			env: []string{"ORCHESTRA_CODEX_TRANSPORT=exec", "PLAYER_FIXTURE=" + fixture("codex_edit.jsonl"), "PLAYER_HANG=1"}},
		{name: "antigravity", args: []string{"antigravity", "full", "", "c1", cwd},
			env: []string{"PLAYER_FIXTURE=" + fixture("agy_edit.jsonl")}},
		{name: "antigravity denied", args: []string{"antigravity", "read-only", "gemini", "", cwd},
			env: []string{"PLAYER_FIXTURE=" + fixture("agy_denied.jsonl")}},
		{name: "app server round trip", args: []string{"codex", "edit", "gpt-x", "", cwd}},
		{name: "app server resume read-only", args: []string{"codex", "read-only", "", "thread-1", cwd}},
		{name: "app server failed turn", args: []string{"codex", "full", "", "", cwd}, env: []string{"PLAYER_SCRIPT=failed"}},
		{name: "app server cancel", args: []string{"codex", "edit", "", "", cwd, "cancel"}, env: []string{"PLAYER_SCRIPT=cancel"}},
		{name: "app server ignores permissions", args: []string{"codex", "edit", "", "", cwd}, env: []string{"PLAYER_SCRIPT=ignore"}},
		{name: "not installed", args: []string{"claude", "edit", "", "", cwd}, noFakes: true},
		{name: "app server not installed", args: []string{"codex", "edit", "", "", cwd}, noFakes: true},
		{name: "bad permission", args: []string{"claude", "yolo", "", "", cwd}},
		{name: "unsafe session id", args: []string{"antigravity", "edit", "", "--x", cwd}},
		{name: "unknown player", args: []string{"nope", "edit", "", "", cwd}},
	}
}

// Whole turns: the events, the commands and stdin the CLIs got, the app server's
// messages, cancel, permission answers and error texts.
func TestPlayersTurns(t *testing.T) {
	ref, cand := playerTool(t, referencePlayersEnv), playerTool(t, candidatePlayersEnv)
	fakes, empty, cwd := fakeCLIs(t), t.TempDir(), t.TempDir()
	testdata, err := filepath.Abs(filepath.Join("..", "..", "internal", "players", "testdata"))
	if err != nil {
		t.Fatal(err)
	}
	fixture := func(name string) string { return filepath.Join(testdata, name) }
	for _, turn := range playerTurns(fixture, cwd) {
		t.Run(turn.name, func(t *testing.T) {
			run := func(program string) (string, string) {
				logFile := filepath.Join(t.TempDir(), "log.jsonl")
				path := fakes
				if turn.noFakes {
					path = empty
				}
				env := envWithout([]string{"PATH", "ORCHESTRA_CODEX_TRANSPORT", "PLAYER_FIXTURE", "PLAYER_EXIT",
					"PLAYER_HANG", "PLAYER_LOG", "PLAYER_SCRIPT"}, append([]string{"PATH=" + path, "PLAYER_LOG=" + logFile}, turn.env...)...)
				out := runPlayerTool(t, program, cwd, env, append([]string{"turn"}, turn.args...)...)
				log, err := os.ReadFile(logFile)
				if err != nil && !os.IsNotExist(err) {
					t.Fatal(err)
				}
				return out, strings.ReplaceAll(string(log), "\r\n", "\n")
			}
			wantOut, wantLog := run(ref)
			gotOut, gotLog := run(cand)
			if gotOut != wantOut {
				t.Errorf("events:\n got %s\nwant %s", gotOut, wantOut)
			}
			if gotLog != wantLog {
				t.Errorf("what the CLI got:\n got %s\nwant %s", gotLog, wantLog)
			}
		})
	}
}

// displayCorpus builds Codex command lines around the shapes DisplayCommand unwraps:
// quotes, spaces, .exe, -NoProfile, upper case, doubled and nested quotes, Unicode
// case folding and trailing newlines. A fixed generator picks the combinations, so
// every run checks the same corpus.
func displayCorpus() []string {
	leads := []string{"", " ", "\t", "\n", "\r\n "}
	opens := []string{"", `"`, `""`}
	paths := []string{"", `C:\WINDOWS\System32\WindowsPowerShell\v1.0\`, "/bin/", "/usr/bin/env ",
		`C:\Program Files\PowerShell\7\`, `x"y\`, "a b/"}
	shells := []string{"powershell", "PowerShell", "POWERSHELL", "pwsh", "PWSH", "bash", "BASH", "sh", "zsh",
		"ſh", "powerſhell", "baſh", "pwsh7", "cmd"}
	exts := []string{"", ".exe", ".EXE", ".Exe", ".cmd"}
	closes := []string{"", `"`, `""`}
	gaps := []string{" ", "  ", "\t", "", "\n"}
	profiles := []string{"", "-NoProfile ", "-noprofile  ", "-NoProfile", "-NOPROFILE\t", "-NoLogo "}
	flags := []string{"-Command", "-command", "-COMMAND", "-c", "-lc", "-LC", "-Lc", "-x", "-Command:"}
	gaps2 := []string{" ", "\n", "", "  "}
	bodies := []string{`'ls -la'`, `'echo ''hi'''`, `"python -c \"print(1)\""`, `''`, `""`, `'a'b'`,
		`"a"b"`, `'unterminated`, "'multi\nline'", "'x' ", "'x'\n", "'x'\r\n", "\"x\"\t", `"say ""hi"""`,
		`'it''s "nested"'`, `"it's 'nested'"`, `'ſ K'`, `git status`, "", `'`, `"`}
	lists := [][]string{leads, opens, paths, shells, exts, closes, gaps, profiles, flags, gaps2, bodies}
	corpus := []string{"", " ", "git status", `"C:\WINDOWS\System32\WindowsPowerShell\v1.0\powershell.exe" -Command 'cat a.txt'`,
		"/bin/bash -lc 'ls -la'"}
	// Half the lines pick from every choice; the other half mostly from the choices of a
	// wrapper that unwraps (the first ones of each list), with a matching flag.
	good := []int{len(leads), 2, len(paths), 11, 4, 2, 3, 5, 0, 2, 17}
	seed := uint64(0x2c2)
	next := func(n int) int {
		seed = seed*6364136223846793005 + 1442695040888963407
		return int((seed >> 33) % uint64(n))
	}
	for n := 0; n < 30000; n++ {
		var b strings.Builder
		shell := ""
		for i, list := range lists {
			choices := list
			if n%2 == 1 && next(8) != 0 {
				switch {
				case i == 8 && strings.Contains(strings.ToLower(shell), "sh") && !strings.Contains(shell, "pwsh") && !strings.Contains(strings.ToLower(shell), "power"):
					choices = []string{"-c", "-lc", "-LC", "-Lc"}
				case i == 8:
					choices = []string{"-Command", "-command", "-COMMAND"}
				default:
					choices = list[:good[i]]
				}
			}
			pick := choices[next(len(choices))]
			if i == 3 {
				shell = pick
			}
			b.WriteString(pick)
		}
		corpus = append(corpus, b.String())
	}
	return corpus
}

// Codex's command display: Go's regular expressions against the Rust port.
func TestPlayersDisplayCommandMatches(t *testing.T) {
	ref, cand := playerTool(t, referencePlayersEnv), playerTool(t, candidatePlayersEnv)
	input, err := json.Marshal(displayCorpus())
	if err != nil {
		t.Fatal(err)
	}
	run := func(program string) []string {
		ctx, cancel := context.WithTimeout(context.Background(), playerToolLimit)
		defer cancel()
		cmd := exec.CommandContext(ctx, program, "display")
		cmd.Stdin = bytes.NewReader(input)
		out, err := cmd.Output()
		if err != nil {
			t.Fatalf("%s display: %v", filepath.Base(program), err)
		}
		var shown []string
		if err := json.Unmarshal(out, &shown); err != nil {
			t.Fatalf("%s display: %v", filepath.Base(program), err)
		}
		return shown
	}
	corpus, want, got := displayCorpus(), run(ref), run(cand)
	if len(want) != len(corpus) || len(got) != len(corpus) {
		t.Fatalf("lengths: corpus %d, reference %d, candidate %d", len(corpus), len(want), len(got))
	}
	unwrapped, bad := 0, 0
	for i := range corpus {
		if want[i] != corpus[i] {
			unwrapped++
		}
		if got[i] != want[i] {
			bad++
			if bad <= 20 {
				t.Errorf("%q:\n got %q\nwant %q", corpus[i], got[i], want[i])
			}
		}
	}
	if bad > 0 {
		t.Errorf("%d of %d command lines differ", bad, len(corpus))
	}
	// The corpus must exercise the unwrapping, not only lines left alone.
	if unwrapped < len(corpus)/20 {
		t.Errorf("only %d of %d command lines were unwrapped", unwrapped, len(corpus))
	}
	t.Logf("%d command lines, %d unwrapped", len(corpus), unwrapped)
}