package openrouter

import (
	"errors"
	"testing"
)

// Rust: copy as a test of the macOS `security -i` line (Go: credentials_security_test.go).
func TestSecurityAddLineQuotesEachField(t *testing.T) {
	line, err := securityAddLine("agent-orchestra", "open'router", "sk-x")
	if err != nil {
		t.Fatal(err)
	}
	want := `add-generic-password -U -s 'agent-orchestra' -a 'open'"'"'router' -w 'sk-x'` + "\n"
	if line != want {
		t.Fatalf("line = %q, want %q", line, want)
	}
}

func TestSecurityAddLineRefusesLineBreaksAndNUL(t *testing.T) {
	for _, bad := range []string{"a\nb", "a\rb", "a\x00b", "\n", "x\r\n"} {
		cases := [][3]string{
			{bad, "openrouter", "sk-x"},
			{"agent-orchestra", bad, "sk-x"},
			{"agent-orchestra", "openrouter", bad},
		}
		for _, c := range cases {
			line, err := securityAddLine(c[0], c[1], c[2])
			var ce *CredentialError
			if !errors.As(err, &ce) || ce.Message != saveKeyFailed {
				t.Fatalf("securityAddLine(%q, %q, <value>) = %q, %v; want the save error", c[0], c[1], line, err)
			}
			if line != "" {
				t.Fatalf("a refused line was still built: %q", line)
			}
		}
	}
}
