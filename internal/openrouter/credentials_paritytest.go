//go:build paritytest

package openrouter

// GetKeyAt and SetKeyAt exist only in builds with the paritytest tag, for the test
// tool tests/parity/keytool. The app itself always uses KeyringService and
// KeyringAccount, so the released program has no way to reach another entry.

// GetKeyAt is GetKey for a chosen keyring service and account.
func GetKeyAt(service, account string) (string, error) { return getKeyAt(service, account) }

// SetKeyAt is SetKey for a chosen keyring service and account.
func SetKeyAt(service, account, value string) error { return setKeyAt(service, account, value) }
