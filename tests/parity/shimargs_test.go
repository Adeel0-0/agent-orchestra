package parity

import (
	"encoding/json"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"testing"
)

// cr and tab are built from their codes so that no editing tool can change them.
var (
	cr  = string(rune(13))
	tab = string(rune(9))
)

// shimScript is a .cmd file like the ones npm installs, except that it saves what it
// receives instead of passing it on: its whole argument text (%*) on the first line,
// and the first nine arguments as cmd.exe splits them on the second. It switches the
// console to UTF-8 while it writes, so that non-ASCII text is saved the same way on
// every machine, then switches it back.
var shimScript = strings.Join([]string{
	"@echo off",
	`for /f "tokens=2 delims=:." %%c in ('chcp') do set "oldcp=%%c"`,
	"chcp 65001 >nul",
	`> "%~dp0received.txt" echo [%*]`,
	`>> "%~dp0received.txt" echo [%1] [%2] [%3] [%4] [%5] [%6] [%7] [%8] [%9]`,
	"chcp %oldcp% >nul",
	"exit /b 0",
	"",
}, cr+newline)

// shimArgsCase is one start of the shim. goWant is what the shim received from Go,
// measured on Windows. rustWant, when set, is a measured, approved difference: what
// it receives from Rust instead.
type shimArgsCase struct {
	name     string
	args     []string
	goWant   string
	rustWant string
}

// shimArgsCases use only arguments that pass the cmd.exe guard (no & | < > ^ % " !
// and no line breaks), since the guard refuses the others before anything starts.
func shimArgsCases() []shimArgsCase {
	return []shimArgsCase{
		{
			name:   "no arguments",
			args:   nil,
			goWant: "[]\n[] [] [] [] [] [] [] [] []",
		},
		{
			name:   "plain words",
			args:   []string{"plain", "words", "--flag"},
			goWant: "[plain words --flag]\n[plain] [words] [--flag] [] [] [] [] [] []",
		},
		{
			name:   "empty",
			args:   []string{""},
			goWant: "[\"\"]\n[\"\"] [] [] [] [] [] [] [] []",
		},
		{
			name:   "empty between words",
			args:   []string{"a", "", "b"},
			goWant: "[a \"\" b]\n[a] [\"\"] [b] [] [] [] [] [] []",
		},
		{
			name:   "space only",
			args:   []string{" "},
			goWant: "[\" \"]\n[\" \"] [] [] [] [] [] [] [] []",
		},
		{
			name:   "space",
			args:   []string{"a b"},
			goWant: "[\"a b\"]\n[\"a b\"] [] [] [] [] [] [] [] []",
		},
		{
			name:   "two arguments with spaces",
			args:   []string{"a b", "c d"},
			goWant: "[\"a b\" \"c d\"]\n[\"a b\"] [\"c d\"] [] [] [] [] [] [] []",
		},
		{
			name:   "leading and trailing spaces",
			args:   []string{" lead", "trail "},
			goWant: "[\" lead\" \"trail \"]\n[\" lead\"] [\"trail \"] [] [] [] [] [] [] []",
		},
		{
			name:   "only a backslash",
			args:   []string{`\`},
			goWant: "[\\]\n[\\] [] [] [] [] [] [] [] []",
			// Approved difference, listed in docs/rust/PORTING.md ("How a .cmd or
			// .bat file is started"): Rust's standard library quotes for cmd.exe.
			rustWant: "[\"\\\\\"]\n[\"\\\\\"] [] [] [] [] [] [] [] []",
		},
		{
			name:   "trailing backslash",
			args:   []string{`dir\`},
			goWant: "[dir\\]\n[dir\\] [] [] [] [] [] [] [] []",
			// Approved difference, listed in docs/rust/PORTING.md ("How a .cmd or
			// .bat file is started"): Rust's standard library quotes for cmd.exe.
			rustWant: "[\"dir\\\\\"]\n[\"dir\\\\\"] [] [] [] [] [] [] [] []",
		},
		{
			name:   "space and trailing backslash",
			args:   []string{`a b\`},
			goWant: "[\"a b\\\\\"]\n[\"a b\\\\\"] [] [] [] [] [] [] [] []",
		},
		{
			name:   "two trailing backslashes",
			args:   []string{`a b\\`, `x\\`},
			goWant: "[\"a b\\\\\\\\\" x\\\\]\n[\"a b\\\\\\\\\"] [x\\\\] [] [] [] [] [] [] []",
			// Approved difference, listed in docs/rust/PORTING.md ("How a .cmd or
			// .bat file is started"): Rust's standard library quotes for cmd.exe.
			rustWant: "[\"a b\\\\\\\\\" \"x\\\\\\\\\"]\n[\"a b\\\\\\\\\"] [\"x\\\\\\\\\"] [] [] [] [] [] [] []",
		},
		{
			name:   "drive path with a space",
			args:   []string{`c:\x y\`},
			goWant: "[\"c:\\x y\\\\\"]\n[\"c:\\x y\\\\\"] [] [] [] [] [] [] [] []",
		},
		{
			name:   "program files path",
			args:   []string{`C:\Program Files\app`},
			goWant: "[\"C:\\Program Files\\app\"]\n[\"C:\\Program Files\\app\"] [] [] [] [] [] [] [] []",
		},
		{
			name:   "inner backslashes",
			args:   []string{`a\b\\c`, `\\server\share`},
			goWant: "[a\\b\\\\c \\\\server\\share]\n[a\\b\\\\c] [\\\\server\\share] [] [] [] [] [] [] []",
		},
		{
			name:   "equals",
			args:   []string{"p=q", "--flag=1"},
			goWant: "[p=q --flag=1]\n[p] [q] [--flag] [1] [] [] [] [] []",
			// Approved difference, listed in docs/rust/PORTING.md ("How a .cmd or
			// .bat file is started"): Rust's standard library quotes for cmd.exe.
			rustWant: "[\"p=q\" \"--flag=1\"]\n[\"p=q\"] [\"--flag=1\"] [] [] [] [] [] [] []",
		},
		{
			name:   "comma",
			args:   []string{"a,b"},
			goWant: "[a,b]\n[a] [b] [] [] [] [] [] [] []",
			// Approved difference, listed in docs/rust/PORTING.md ("How a .cmd or
			// .bat file is started"): Rust's standard library quotes for cmd.exe.
			rustWant: "[\"a,b\"]\n[\"a,b\"] [] [] [] [] [] [] [] []",
		},
		{
			name:   "semicolon",
			args:   []string{"a;b"},
			goWant: "[a;b]\n[a] [b] [] [] [] [] [] [] []",
			// Approved difference, listed in docs/rust/PORTING.md ("How a .cmd or
			// .bat file is started"): Rust's standard library quotes for cmd.exe.
			rustWant: "[\"a;b\"]\n[\"a;b\"] [] [] [] [] [] [] [] []",
		},
		{
			name:   "separators alone",
			args:   []string{"=", ",", ";"},
			goWant: "[= , ;]\n[] [] [] [] [] [] [] [] []",
			// Approved difference, listed in docs/rust/PORTING.md ("How a .cmd or
			// .bat file is started"): Rust's standard library quotes for cmd.exe.
			rustWant: "[\"=\" \",\" \";\"]\n[\"=\"] [\",\"] [\";\"] [] [] [] [] [] []",
		},
		{
			name:   "tab",
			args:   []string{"a" + tab + "b"},
			goWant: "[\"a\tb\"]\n[\"a\tb\"] [] [] [] [] [] [] [] []",
		},
		{
			name:   "non-ASCII",
			args:   []string{"café", "日本語"},
			goWant: "[café 日本語]\n[café] [日本語] [] [] [] [] [] [] []",
		},
		{
			name:   "wildcards",
			args:   []string{"*?", "*.txt"},
			goWant: "[*? *.txt]\n[*?] [*.txt] [] [] [] [] [] [] []",
		},
		{
			name:   "parentheses",
			args:   []string{"(x)", "a)b"},
			goWant: "[(x) a)b]\n[(x)] [a)b] [] [] [] [] [] [] []",
			// Approved difference, listed in docs/rust/PORTING.md ("How a .cmd or
			// .bat file is started"): Rust's standard library quotes for cmd.exe.
			rustWant: "[\"(x)\" \"a)b\"]\n[\"(x)\"] [\"a)b\"] [] [] [] [] [] [] []",
		},
		{
			name:   "quote marks other than double",
			args:   []string{"it's", "a" + "`" + "b"},
			goWant: "[it's a`b]\n[it's] [a`b] [] [] [] [] [] [] []",
			// Approved difference, listed in docs/rust/PORTING.md ("How a .cmd or
			// .bat file is started"): Rust's standard library quotes for cmd.exe.
			rustWant: "[\"it's\" \"a`b\"]\n[\"it's\"] [\"a`b\"] [] [] [] [] [] [] []",
		},
		{
			name:   "punctuation",
			args:   []string{"@at", "#hash", "~tilde", "$dollar", "+plus", "[x]", "{y}", "/flag", "-", "--"},
			goWant: "[@at #hash ~tilde $dollar +plus [x] {y} /flag - --]\n[@at] [#hash] [~tilde] [$dollar] [+plus] [[x]] [{y}] [/flag] [-]",
			// Approved difference, listed in docs/rust/PORTING.md ("How a .cmd or
			// .bat file is started"): Rust's standard library quotes for cmd.exe.
			rustWant: "[@at #hash \"~tilde\" $dollar +plus \"[x]\" \"{y}\" /flag - --]\n[@at] [#hash] [\"~tilde\"] [$dollar] [+plus] [\"[x]\"] [\"{y}\"] [/flag] [-]",
		},
		{
			name:   "dots and colons",
			args:   []string{".", "a:b", `..\x`},
			goWant: "[. a:b ..\\x]\n[.] [a:b] [..\\x] [] [] [] [] [] []",
		},
		{
			name:   "URL",
			args:   []string{"https://example.com/a?b=c"},
			goWant: "[https://example.com/a?b=c]\n[https://example.com/a?b] [c] [] [] [] [] [] [] []",
			// Approved difference, listed in docs/rust/PORTING.md ("How a .cmd or
			// .bat file is started"): Rust's standard library quotes for cmd.exe.
			rustWant: "[\"https://example.com/a?b=c\"]\n[\"https://example.com/a?b=c\"] [] [] [] [] [] [] [] []",
		},
		{
			name:   "mixed",
			args:   []string{"plain", "p=q", "a b", `c:\x y\`, "a,b"},
			goWant: "[plain p=q \"a b\" \"c:\\x y\\\\\" a,b]\n[plain] [p] [q] [\"a b\"] [\"c:\\x y\\\\\"] [a] [b] [] []",
			// Approved difference, listed in docs/rust/PORTING.md ("How a .cmd or
			// .bat file is started"): Rust's standard library quotes for cmd.exe.
			rustWant: "[plain \"p=q\" \"a b\" \"c:\\x y\\\\\" \"a,b\"]\n[plain] [\"p=q\"] [\"a b\"] [\"c:\\x y\\\\\"] [\"a,b\"] [] [] [] []",
		},
	}
}

// TestShimReceivesTheSameArguments starts a .cmd file with each tool and compares
// what the file receives. Go must match what was measured. The candidate must match
// Go, or, only when it is the Rust tool, an approved difference listed in
// docs/rust/PORTING.md, so that a new difference fails.
func TestShimReceivesTheSameArguments(t *testing.T) {
	if runtime.GOOS != "windows" {
		t.Skip(".cmd files run through cmd.exe only on Windows; elsewhere arguments go straight to the program")
	}
	ref, cand := procTool(t, referenceProcsEnv), procTool(t, candidateProcsEnv)
	rustCandidate := os.Getenv(candidateProcsEnv) != ""
	root := t.TempDir()
	shim := filepath.Join(root, "agent.cmd")
	writeFile(t, shim, shimScript, 0o755)
	for i, c := range shimArgsCases() {
		t.Run(c.name, func(t *testing.T) {
			goGot := shimReceived(t, ref, root, shim, c.args)
			candGot := shimReceived(t, cand, root, shim, c.args)
			t.Logf("measured case %d: go=%q candidate=%q", i, goGot, candGot)
			if goGot != c.goWant {
				t.Errorf("reference: shim received %q, want %q", goGot, c.goWant)
			}
			switch {
			case candGot == goGot:
			case rustCandidate && c.rustWant != "" && candGot == c.rustWant:
				t.Logf("candidate shows the approved difference listed in docs/rust/PORTING.md")
			default:
				t.Errorf("candidate: shim received %q, reference %q (approved difference: %q)", candGot, goGot, c.rustWant)
			}
		})
	}
}

// shimReceived starts the shim with args through one tool and returns what the shim
// saved, with Windows line endings turned into newlines. If the tool doesn't print
// "ok", its output is returned instead, so that it is compared too.
func shimReceived(t *testing.T, program, dir, shim string, args []string) string {
	t.Helper()
	received := filepath.Join(dir, "received.txt")
	if err := os.Remove(received); err != nil && !errors.Is(err, os.ErrNotExist) {
		t.Fatal(err)
	}
	out := runProcTool(t, program, dir, nil, append([]string{"start", shim}, args...)...)
	if out != "ok" {
		return out
	}
	data, err := os.ReadFile(received)
	if err != nil {
		t.Fatalf("%s started the shim but it saved nothing: %v", filepath.Base(program), err)
	}
	return strings.TrimRight(strings.ReplaceAll(string(data), cr, ""), newline)
}

// nodeShim is a .cmd file like the ones npm installs: it hands %* to Node, which
// splits it with Microsoft C rules, as agent CLIs do.
var nodeShim = strings.Join([]string{"@node \"%~dp0dump.js\" %*", ""}, cr+newline)

var nodeDump = "require('fs').writeFileSync(__dirname + '/node-received.json', JSON.stringify(process.argv.slice(2)));" + newline

// TestNodeBehindAShimGetsTheArgumentsSent checks what matters for agent CLIs: the
// program behind an npm-style .cmd shim must receive exactly the arguments each tool
// was given. It shows that the quoting difference measured above changes nothing
// for such programs. It needs Node on PATH.
func TestNodeBehindAShimGetsTheArgumentsSent(t *testing.T) {
	if runtime.GOOS != "windows" {
		t.Skip(".cmd files run through cmd.exe only on Windows")
	}
	if _, err := exec.LookPath("node"); err != nil {
		t.Skip("Node is not on PATH")
	}
	ref, cand := procTool(t, referenceProcsEnv), procTool(t, candidateProcsEnv)
	root := t.TempDir()
	shim := filepath.Join(root, "agent.cmd")
	writeFile(t, shim, nodeShim, 0o755)
	writeFile(t, filepath.Join(root, "dump.js"), nodeDump, 0o644)
	for _, c := range shimArgsCases() {
		t.Run(c.name, func(t *testing.T) {
			for name, program := range map[string]string{"reference": ref, "candidate": cand} {
				got := nodeReceived(t, program, root, shim, c.args)
				if !slices.Equal(got, c.args) && !(len(got) == 0 && len(c.args) == 0) {
					t.Errorf("%s: Node received %q, want %q", name, got, c.args)
				}
			}
		})
	}
}

func nodeReceived(t *testing.T, program, dir, shim string, args []string) []string {
	t.Helper()
	received := filepath.Join(dir, "node-received.json")
	if err := os.Remove(received); err != nil && !errors.Is(err, os.ErrNotExist) {
		t.Fatal(err)
	}
	if out := runProcTool(t, program, dir, nil, append([]string{"start", shim}, args...)...); out != "ok" {
		t.Fatalf("%s: %s", filepath.Base(program), out)
	}
	data, err := os.ReadFile(received)
	if err != nil {
		t.Fatalf("%s started the shim but Node saved nothing: %v", filepath.Base(program), err)
	}
	var got []string
	if err := json.Unmarshal(data, &got); err != nil {
		t.Fatal(err)
	}
	return got
}
