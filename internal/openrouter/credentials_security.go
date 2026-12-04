package openrouter

import (
	"fmt"
	"strings"
)

// securityAddLine is the `security -i` command that saves a key on macOS. It
// refuses line breaks and NUL in any field: security(1) reads one command per
// line, so a newline would start a second command, and NUL cuts the line short.
// Single quotes alone cannot protect against either.
func securityAddLine(service, account, value string) (string, error) {
	for _, field := range []string{service, account, value} {
		if strings.ContainsAny(field, "\n\r\x00") {
			return "", &CredentialError{Message: saveKeyFailed}
		}
	}
	return fmt.Sprintf("add-generic-password -U -s %s -a %s -w %s\n",
		securityQuote(service), securityQuote(account), securityQuote(value)), nil
}

// securityQuote single-quotes s for security(1)'s interactive parser.
func securityQuote(s string) string {
	return "'" + strings.ReplaceAll(s, "'", `'"'"'`) + "'"
}
