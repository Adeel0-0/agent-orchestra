//go:build darwin

package openrouter

import (
	"io"
	"os/exec"
)

// setNative stores the key as plain text the way Python keyring's macOS backend
// does. go-keyring would store "go-keyring-base64:..." which Python cannot read.
// The secret goes to `security -i` on stdin, never on a command line.
func setNative(service, account, value string) error {
	line, err := securityAddLine(service, account, value)
	if err != nil {
		return err
	}
	cmd := exec.Command("/usr/bin/security", "-i")
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return err
	}
	cmd.Stdout, cmd.Stderr = io.Discard, io.Discard
	if err := cmd.Start(); err != nil {
		return err
	}
	_, werr := io.WriteString(stdin, line)
	cerr := stdin.Close()
	if err := cmd.Wait(); err != nil {
		return err
	}
	if werr != nil {
		return werr
	}
	return cerr
}
