package parity

import "testing"

// TestHidePortOnlyTouchesEchoedHosts guards the normalisation used to compare app
// server answers: a port that happens to appear inside another number (the UI bundle
// has 33554432) must not be replaced, or the comparison fails depending on which
// random port each server got.
func TestHidePortOnlyTouchesEchoedHosts(t *testing.T) {
	cases := []struct{ in, want string }{
		{"http://127.0.0.1:33554", "http://127.0.0.1:{port}"},
		{"Host: localhost:33554.", "Host: localhost:{port}."},
		{"127.0.0.1:33554/x and :33554,", "127.0.0.1:{port}/x and :{port},"},
		{"n&33554432", "n&33554432"},
		{"x:335544", "x:335544"},
		{"Content-Length: 33554", "Content-Length: 33554"},
		{"no port here", "no port here"},
	}
	for _, c := range cases {
		if got := hidePort(c.in, "33554"); got != c.want {
			t.Errorf("hidePort(%q) = %q, want %q", c.in, got, c.want)
		}
	}
}
