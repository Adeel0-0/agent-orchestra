package parity

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"testing"
	"time"
)

// Key tools are small test programs that save, read and delete a key in the real OS
// keyring with the real code of one language (see keytool/main.go). Set these to the
// full paths of two tools to compare them. Without them, the Go tool is compared with
// itself.
const (
	referenceKeysEnv = "PARITY_REFERENCE_KEYS"
	candidateKeysEnv = "PARITY_CANDIDATE_KEYS"
	// keysEnv=1 turns the key tests on. They write to the real OS keyring (only under
	// test service names), so an ordinary `go test ./...` never runs them.
	keysEnv = "PARITY_KEYS"
)

const (
	// keyService is the test-only keyring service. It is never the app's own
	// ("agent-orchestra"), and the key tool refuses that name too.
	keyService = "agent-orchestra-parity-test"
	// Made-up keys in OpenRouter's format. Never a real key.
	fakeKey      = "sk-or-v1-FAKE-parity-0000"
	otherFakeKey = "sk-or-v1-FAKE-parity-1111"
	// otherAccount is a second user name for the Windows fallback target.
	otherAccount = "parity-other"
	// keyToolLimit is the longest one key tool run may take.
	keyToolLimit = 30 * time.Second
)

var keyToolOnce struct {
	sync.Once
	dir, path string
	err       error
}

func buildKeyTool(out string, extra ...string) error {
	// The paritytest tag gives the tool openrouter.GetKeyAt and SetKeyAt, which the
	// released program does not have.
	args := append([]string{"build", "-p", "2", "-tags", "paritytest", "-o", out}, extra...)
	cmd := exec.Command("go", append(args, "./tests/parity/keytool")...)
	cmd.Dir = filepath.Join("..", "..")
	if text, err := cmd.CombinedOutput(); err != nil {
		return fmt.Errorf("go build keytool: %w\n%s", err, text)
	}
	return nil
}

func keyTool(t *testing.T, env string) string {
	t.Helper()
	if path := os.Getenv(env); path != "" {
		if !filepath.IsAbs(path) {
			t.Fatalf("%s must be a full path, got %q", env, path)
		}
		return path
	}
	keyToolOnce.Do(func() {
		keyToolOnce.dir, keyToolOnce.err = os.MkdirTemp("", "parity-keytool")
		if keyToolOnce.err != nil {
			return
		}
		keyToolOnce.path = filepath.Join(keyToolOnce.dir, exeName("keytool"))
		keyToolOnce.err = buildKeyTool(keyToolOnce.path)
	})
	if keyToolOnce.err != nil {
		t.Fatal(keyToolOnce.err)
	}
	return keyToolOnce.path
}

// runKeyTool runs one key tool with stdin and returns its stdout without the line
// ending, followed by " (exit 1)" when it reported an error. Wrong arguments (exit 2),
// another exit code or a hang fail the test. The key goes on stdin, never in the
// arguments, so it can't appear in a process list or a test log.
func runKeyTool(t *testing.T, program, stdin string, args ...string) string {
	t.Helper()
	result, code := runKeyToolCode(t, program, stdin, args...)
	switch code {
	case 0:
		return result
	case 1:
		return result + " (exit 1)"
	}
	t.Fatalf("%s %q: exit %d\nstdout: %s", filepath.Base(program), args, code, result)
	return ""
}

// runKeyToolCode runs one key tool with stdin and returns its stdout without the line
// ending, and its exit code. A tool that can't start or hangs fails the test.
func runKeyToolCode(t *testing.T, program, stdin string, args ...string) (string, int) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), keyToolLimit)
	defer cancel()
	cmd := exec.CommandContext(ctx, program, args...)
	cmd.Stdin = strings.NewReader(stdin)
	var stderr strings.Builder
	cmd.Stderr = &stderr
	out, err := cmd.Output()
	result := strings.TrimRight(string(out), "\r\n")
	var exit *exec.ExitError
	switch {
	case err == nil:
		return result, 0
	case errors.As(err, &exit) && ctx.Err() == nil:
		return result, exit.ExitCode()
	}
	t.Fatalf("%s %q: %v\nstdout: %s\nstderr: %s", filepath.Base(program), args, err, out, stderr.String())
	return "", 0
}

// found is what a key tool prints for a saved key.
func found(key string) string {
	sum := sha256.Sum256([]byte(key))
	return fmt.Sprintf("found %d %s", len(key), hex.EncodeToString(sum[:])[:12])
}

// keyTools returns the two tools after checking that the tests may and can use the
// keyring. On Linux they are skipped when no Secret Service is reachable.
func keyTools(t *testing.T) (ref, cand string) {
	t.Helper()
	if os.Getenv(keysEnv) != "1" {
		t.Skipf("set %s=1 to run the key tests: they use the real OS keyring (test service names only)", keysEnv)
	}
	ref, cand = keyTool(t, referenceKeysEnv), keyTool(t, candidateKeysEnv)
	if out := runKeyTool(t, ref, "", "read", keyService); strings.HasPrefix(out, "error:") {
		if runtime.GOOS == "linux" {
			t.Skipf("no Secret Service is reachable (start a D-Bus session and gnome-keyring to run this): %s", out)
		}
		t.Fatalf("the reference cannot read the keyring: %s", out)
	}
	return ref, cand
}

// cleanKeys deletes the test entries now and when the test ends, even if it fails.
// The reference tool does it, so a broken candidate can't leave entries behind.
func cleanKeys(t *testing.T, ref string, accounts ...string) {
	t.Helper()
	clean := func() {
		for _, account := range append([]string{"openrouter"}, accounts...) {
			if out := runKeyTool(t, ref, "", "delete", keyService, account); out != "ok" {
				t.Errorf("could not delete the test entry for %s: %s", account, out)
			}
		}
	}
	clean()
	t.Cleanup(clean)
}

type keyStep struct {
	tool  string // "writer", "reader", "reference" or "candidate"
	stdin string
	args  []string
	want  string
}

// Special wants: "record:<name>" accepts any output and remembers it under name,
// and "same:<name>" wants exactly the output remembered under name.
func runKeySteps(t *testing.T, tools map[string]string, steps []keyStep) {
	t.Helper()
	recorded := map[string]string{}
	for i, s := range steps {
		got := runKeyTool(t, tools[s.tool], s.stdin, s.args...)
		want := s.want
		if name, ok := strings.CutPrefix(want, "record:"); ok {
			recorded[name], want = got, got
		} else if name, ok := strings.CutPrefix(want, "same:"); ok {
			want = recorded[name]
		}
		if got != want {
			t.Fatalf("step %d, %s %q: got %q, want %q", i, s.tool, s.args, got, want)
		}
	}
}

// quoteKeySteps saves key with the writer and reads it with both tools. On macOS,
// Go's `security -i` quoting drops a backslash and can't save a single quote (Go
// quirks that Rust copies), so there both tools save the key in turn and must give
// the same save result and read back the same thing, not the key as sent.
func quoteKeySteps(key string) []keyStep {
	if runtime.GOOS != "darwin" {
		return []keyStep{
			{"writer", key, []string{"save", keyService}, "ok"},
			{"reader", "", []string{"read", keyService}, found(key)},
		}
	}
	// Each tool starts from no key, so a failed save reads back the same "none".
	return []keyStep{
		{"reference", "", []string{"delete", keyService}, "ok"},
		{"reference", key, []string{"save", keyService}, "record:save"},
		{"reference", "", []string{"read", keyService}, "record:read"},
		{"candidate", "", []string{"read", keyService}, "same:read"},
		{"reference", "", []string{"delete", keyService}, "ok"},
		{"candidate", key, []string{"save", keyService}, "same:save"},
		{"candidate", "", []string{"read", keyService}, "same:read"},
		{"reference", "", []string{"read", keyService}, "same:read"},
	}
}

// quoteKeys are made-up keys with a backslash, double and single quotes, and a
// trailing backslash: macOS saves keys through `security -i`, which parses quotes.
var quoteKeys = [4]string{
	`sk-or-v1-FAKE\parity`,
	`sk-or-v1-FAKE"parity"`,
	`sk-or-v1-FAKE'parity'`,
	`sk-or-v1-FAKE-parity\`,
}

// TestSavedKeysMatch saves a key with one tool and reads, replaces and deletes it
// with the other, in both directions (Go: TestWindowsVaultUsesPythonKeyringLayout).
func TestSavedKeysMatch(t *testing.T) {
	ref, cand := keyTools(t)
	for _, d := range []struct{ name, writer, reader string }{
		{"reference saves, candidate reads", ref, cand},
		{"candidate saves, reference reads", cand, ref},
	} {
		t.Run(d.name, func(t *testing.T) {
			cleanKeys(t, ref)
			steps := []keyStep{
				{"reader", "", []string{"read", keyService}, "none"},
				{"writer", fakeKey, []string{"save", keyService}, "ok"},
				{"reader", "", []string{"read", keyService}, found(fakeKey)},
				{"writer", "", []string{"read", keyService}, found(fakeKey)},
				{"writer", otherFakeKey, []string{"save", keyService}, "ok"},
				{"reader", "", []string{"read", keyService}, found(otherFakeKey)},
			}
			// Characters the macOS `security -i` quoting must treat like Go.
			for _, key := range quoteKeys {
				steps = append(steps, quoteKeySteps(key)...)
			}
			steps = append(steps,
				keyStep{"reader", "", []string{"delete", keyService}, "ok"},
				keyStep{"writer", "", []string{"read", keyService}, "none"},
				keyStep{"reader", "", []string{"read", keyService}, "none"},
			)
			runKeySteps(t, map[string]string{"writer": d.writer, "reader": d.reader, "reference": ref, "candidate": cand}, steps)
		})
	}
}

// TestBadKeysAreRefused checks that both tools refuse the same keys with the same
// message, and save nothing (Go: TestCredentialsUseKeyringAndValidateWhitespace).
func TestBadKeysAreRefused(t *testing.T) {
	ref, cand := keyTools(t)
	cleanKeys(t, ref)
	refused := "error: The API key must be non-empty and contain no whitespace. (exit 1)"
	for _, bad := range []string{"", "   ", fakeKey + newline, "sk-or-v1 FAKE", "sk-or-v1\tFAKE", "sk" + string(rune(0x1f)) + "FAKE"} {
		for _, tool := range []string{"reference", "candidate"} {
			runKeySteps(t, map[string]string{"reference": ref, "candidate": cand}, []keyStep{
				{tool, bad, []string{"save", keyService}, refused},
				{"reference", "", []string{"read", keyService}, "none"},
			})
		}
	}
}

// TestFallbackTargetMatches checks the Windows layout where the service target
// belongs to another user name, so the key is read from "openrouter@<service>", and
// that saving over it keeps the other user's key under "<user>@<service>" (Go:
// TestWindowsVaultReadsPythonCompoundTargetAndKeepsOtherUser).
func TestFallbackTargetMatches(t *testing.T) {
	if runtime.GOOS != "windows" {
		t.Skip("the fallback target exists only in the Windows Credential Manager")
	}
	ref, cand := keyTools(t)
	for _, d := range []struct{ name, reader, writer string }{
		{"candidate reads and saves", cand, cand},
		{"reference reads and saves", ref, ref},
	} {
		t.Run(d.name, func(t *testing.T) {
			cleanKeys(t, ref, otherAccount)
			runKeySteps(t, map[string]string{"reference": ref, "reader": d.reader, "writer": d.writer}, []keyStep{
				// Go's own save makes the layout: saving for another user while the
				// target holds our key moves our key to openrouter@<service>.
				{"reference", fakeKey, []string{"save", keyService}, "ok"},
				{"reference", otherFakeKey, []string{"save", keyService, otherAccount}, "ok"},
				{"reader", "", []string{"read", keyService}, found(fakeKey)},
				{"reader", "", []string{"read", keyService, otherAccount}, found(otherFakeKey)},
				// Saving over the other user's target must keep their key.
				{"writer", fakeKey, []string{"save", keyService}, "ok"},
				{"reference", "", []string{"read", keyService}, found(fakeKey)},
				{"reference", "", []string{"read", keyService, otherAccount}, found(otherFakeKey)},
			})
		})
	}
}

// refusedNames are argument lists naming something other than the test entries. The
// key tools must refuse each one (exit 2) before any keyring call: the app's own
// service, its case variants (Windows target names ignore case), names with a
// trailing space or dot (Windows drops those), the Windows fallback target of the
// real entry, other non-ASCII or case variants of the test names, and accounts other
// than the two test accounts.
var refusedNames = [][]string{
	{"agent-orchestra"},
	{"Agent-Orchestra"},
	{"AGENT-ORCHESTRA"},
	{"agent-orchestra "},
	{"agent-orchestra."},
	{"openrouter@agent-orchestra"},
	{" " + keyService},
	{keyService + " "},
	{keyService + "."},
	{"AGENT-ORCHESTRA-PARITY-TEST"},
	{"agent-orchestra-parity-t\u00e9st"},
	{""},
	{keyService, "someone"},
	{keyService, "OpenRouter"},
	{keyService, "openrouter "},
	{keyService, "openrouter."},
	{keyService, "openr\u00f6uter"},
	{keyService, ""},
}

// TestKeyToolsRefuseOtherNames needs no keyring and no PARITY_KEYS: both tools must
// refuse every name outside the allowlist with exit 2 and no output. Each run saves a
// key the app would refuse (it has a space), so even a tool without the allowlist
// stops at the key check (exit 1) and never reaches the keyring, let alone the real
// entry. read and delete are never run with these names for the same reason.
func TestKeyToolsRefuseOtherNames(t *testing.T) {
	tools := map[string]string{"reference": keyTool(t, referenceKeysEnv), "candidate": keyTool(t, candidateKeysEnv)}
	for _, names := range refusedNames {
		for _, which := range []string{"reference", "candidate"} {
			args := append([]string{"save"}, names...)
			if out, code := runKeyToolCode(t, tools[which], "not a key", args...); code != 2 || out != "" {
				t.Errorf("%s %q: got exit %d and %q, want exit 2 and no output", which, args, code, out)
			}
		}
	}
}

// The name check must notice a tool without the allowlist. Like the check itself, this
// never touches the keyring.
func TestNameCheckCatchesBrokenTool(t *testing.T) {
	skipWithoutOwnBuild(t)
	if os.Getenv(candidateKeysEnv) != "" || os.Getenv(referenceKeysEnv) != "" {
		t.Skip("the broken key tool comes from this checkout, so it is only compared with its own")
	}
	bad := buildBrokenWith(t, broken{"the allowlist is dropped", "tests/parity/keytool/main.go",
		"if service != testService || !testAccounts[account] {", `if service == "" || account == "" {`}, buildKeyTool)
	cmd := exec.Command("go", "test", "-count=1", "-run", "^TestKeyToolsRefuseOtherNames$", ".")
	cmd.Env = append(os.Environ(), candidateKeysEnv+"="+bad)
	out, err := cmd.CombinedOutput()
	if err == nil {
		t.Fatalf("NOT CAUGHT: the name check passed without the allowlist\n%s", out)
	}
	if !strings.Contains(string(out), "--- FAIL: TestKeyToolsRefuseOtherNames") || !strings.Contains(firstFailure(string(out)), "keys_test.go:") {
		t.Fatalf("the name check did not run properly:\n%s", out)
	}
	t.Logf("caught: %s", firstFailure(string(out)))
}

// keyTests are the tests that compare two key tools.
const keyTests = "^(TestSavedKeysMatch|TestBadKeysAreRefused|TestFallbackTargetMatches)$"

// brokenKeyTools each break how a key is saved or read on this system.
func brokenKeyTools() []broken {
	switch runtime.GOOS {
	case "windows":
		return []broken{
			{"the key is read as UTF-8, not UTF-16LE", "internal/openrouter/credentials_windows.go",
				"	if len(blob)%2 == 0 {", "	if false {"},
			{"the fallback target is not read", "internal/openrouter/credentials_windows.go",
				"cred, err = credRead(compoundName(account, service))", "cred, err = nil, nil"},
		}
	case "darwin":
		return []broken{{"an existing key is not replaced", "internal/openrouter/credentials_darwin.go",
			`"add-generic-password -U -s`, `"add-generic-password -s`}}
	}
	return []broken{{"the key is saved with a line ending", "internal/openrouter/credentials_unix.go",
		"keyring.Set(service, account, value)", `keyring.Set(service, account, value+"\n")`}}
}

// The key tests must notice a key tool with each of these mistakes.
func TestKeyTestsCatchBrokenTools(t *testing.T) {
	skipWithoutOwnBuild(t)
	if os.Getenv(candidateKeysEnv) != "" || os.Getenv(referenceKeysEnv) != "" {
		t.Skip("broken key tools come from this checkout, so they are only compared with its own")
	}
	keyTools(t) // skips unless the keyring may and can be used
	// Control run: with an unbroken tool the same command must pass, so a failure
	// below comes from the mistake and not from the setup.
	good := filepath.Join(t.TempDir(), exeName("good"))
	if err := buildKeyTool(good); err != nil {
		t.Fatal(err)
	}
	if out, err := keyTestRun(good); err != nil {
		t.Fatalf("the key tests fail even with an unbroken tool: %v%s", err, out)
	}
	for _, b := range brokenKeyTools() {
		t.Run(b.name, func(t *testing.T) {
			bad := buildBrokenWith(t, b, buildKeyTool)
			out, err := keyTestRun(bad)
			if err == nil {
				t.Fatalf("NOT CAUGHT: the key tests passed with this mistake\n%s", out)
			}
			// Only a failed check in keys_test.go counts, not a failed build or setup.
			if !strings.Contains(string(out), "--- FAIL: Test") || !strings.Contains(firstFailure(string(out)), "keys_test.go:") {
				t.Fatalf("the key tests did not run properly:\n%s", out)
			}
			t.Logf("caught: %s", firstFailure(string(out)))
		})
	}
}

// keyTestRun runs the key tests in a separate `go test`, with candidate as the
// candidate tool.
func keyTestRun(candidate string) ([]byte, error) {
	cmd := exec.Command("go", "test", "-count=1", "-run", keyTests, ".")
	cmd.Env = append(os.Environ(), candidateKeysEnv+"="+candidate)
	return cmd.CombinedOutput()
}
