//go:build paritytest && !windows

package main

import (
	"errors"

	keyring "github.com/zalando/go-keyring"
)

// deleteKey removes the entry openrouter.GetKeyAt reads (Secret Service on Linux,
// the login keychain on macOS). The app never deletes a key, so this is the tool's
// own code.
func deleteKey(service, account string) error {
	if err := keyring.Delete(service, account); err != nil && !errors.Is(err, keyring.ErrNotFound) {
		return err
	}
	return nil
}
