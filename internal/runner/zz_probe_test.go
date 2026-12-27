package runner

import "testing"

// Temporary: the old way, with a nil pointer.
func TestZZFault(t *testing.T) {
	p := startUnstoppable(t, StreamOptions{})
	p.group = nil
	func() {
		defer func() { recover() }()
		p.Kill()
	}()
}
