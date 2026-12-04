//go:build paritytest

// Command keytool saves, reads and deletes an OpenRouter key in the real OS keyring
// with the real Go code, so the comparison suite can run it next to a matching Rust
// tool (see keys_test.go). It is a test tool: it is never built into a release, and it
// is only ever given test-only service names, never the app's own.
//
//	keytool save <service> [<account>]    saves stdin, exactly as given, the way the
//	                                      app saves a key (openrouter.SetKey);
//	                                      prints "ok"
//	keytool read <service> [<account>]    reads the key the way the app does
//	                                      (openrouter.GetKey); prints
//	                                      "found <bytes> <sha256>" or "none"
//	keytool delete <service> [<account>]  removes what read could find: on Windows
//	                                      the targets "<service>" and
//	                                      "<account>@<service>", elsewhere the entry
//	                                      for service and account; prints "ok"
//
// <service> must be exactly "agent-orchestra-parity-test" and <account> exactly
// "openrouter" (the default) or "parity-other". This is an allowlist, checked before
// any keyring call: any other name, including the app's own "agent-orchestra", a case
// variant (Windows target names ignore case), "openrouter@agent-orchestra" or a name
// with extra spaces or dots, exits with 2. <bytes> is the length of the key in UTF-8 bytes
// and <sha256> the first 12 lower-case hex digits of the SHA-256 of those bytes. The
// key itself is never printed. A keyring or validation failure prints
// "error: <message>" and exits with 1. Wrong arguments exit with 2.
//
// The tool is only built with the paritytest tag, which also gives it
// openrouter.GetKeyAt and SetKeyAt.
package main

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"io"
	"os"

	"github.com/Adeel0-0/agent-orchestra/internal/openrouter"
)

// hashDigits is how many hex digits of the SHA-256 are printed.
const hashDigits = 12

// The only names the tool accepts. The app's own entry can never be reached.
const testService = "agent-orchestra-parity-test"

var testAccounts = map[string]bool{"openrouter": true, "parity-other": true}

func main() {
	if len(os.Args) < 3 || len(os.Args) > 4 {
		usage()
	}
	service, account := os.Args[2], openrouter.KeyringAccount
	if len(os.Args) == 4 {
		account = os.Args[3]
	}
	if service != testService || !testAccounts[account] {
		// An allowlist, not a denylist, so this tool can never reach the real key.
		usage()
	}
	switch os.Args[1] {
	case "save":
		value, err := io.ReadAll(os.Stdin)
		if err == nil {
			err = openrouter.SetKeyAt(service, account, string(value))
		}
		report(err, "ok")
	case "read":
		value, err := openrouter.GetKeyAt(service, account)
		report(err, describe(value))
	case "delete":
		report(deleteKey(service, account), "ok")
	default:
		usage()
	}
}

// describe shows a key without revealing it.
func describe(value string) string {
	if value == "" {
		return "none"
	}
	sum := sha256.Sum256([]byte(value))
	return fmt.Sprintf("found %d %s", len(value), hex.EncodeToString(sum[:])[:hashDigits])
}

func report(err error, ok string) {
	if err != nil {
		fmt.Println("error:", err)
		os.Exit(1)
	}
	fmt.Println(ok)
}

func usage() {
	fmt.Fprintln(os.Stderr, "usage: keytool save|read|delete agent-orchestra-parity-test [openrouter|parity-other]")
	os.Exit(2)
}
