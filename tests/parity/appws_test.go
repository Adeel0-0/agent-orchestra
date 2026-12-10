package parity

import (
	"bufio"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"testing"
	"time"
)

// The event stream: GET /api/sessions/<sid>/events as a WebSocket (PR 3B). Both tools
// serve a copy of the same data folder, made by the Go dbtool ("make"), so replayed
// frames must match byte for byte. Frames published while the test runs differ only in
// their "timestamp".

// wsKey is the sample key from RFC 6455.
const wsKey = "dGhlIHNhbXBsZSBub25jZQ=="

// wsFrameLimit is how long the test waits for one expected frame.
const wsFrameLimit = 15 * time.Second

// WebSocket opcodes.
const (
	opText  = 0x1
	opBin   = 0x2
	opClose = 0x8
	opPing  = 0x9
	opPong  = 0xA
)

var timestampPattern = regexp.MustCompile(`"timestamp": [-0-9.eE+]+`)

// seededSessions makes one data folder with the Go dbtool and returns it with the ids
// of its sessions, in the order dbtool printed them.
func seededSessions(t *testing.T) (string, []string) {
	t.Helper()
	tool := filepath.Join(t.TempDir(), exeName("dbtool"))
	if err := buildDBTool(tool); err != nil {
		t.Fatal(err)
	}
	dir := filepath.Join(t.TempDir(), "seed")
	out, err := exec.Command(tool, "make", dir).Output()
	if err != nil {
		t.Fatalf("dbtool make: %v", err)
	}
	var ids []string
	for _, line := range strings.Split(strings.TrimSpace(string(out)), "\n") {
		fields := strings.Fields(line)
		if len(fields) >= 3 && fields[0] == "session" {
			ids = append(ids, fields[len(fields)-1])
		}
	}
	if len(ids) == 0 {
		t.Fatalf("dbtool make printed no sessions:\n%s", out)
	}
	return dir, ids
}

// copyTree copies the regular files and folders under src to dst.
func copyTree(t *testing.T, src, dst string) {
	t.Helper()
	err := filepath.WalkDir(src, func(path string, d os.DirEntry, err error) error {
		if err != nil {
			return err
		}
		rel, err := filepath.Rel(src, path)
		if err != nil {
			return err
		}
		target := filepath.Join(dst, rel)
		if d.IsDir() {
			return os.MkdirAll(target, 0o700)
		}
		data, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		return os.WriteFile(target, data, 0o600)
	})
	if err != nil {
		t.Fatal(err)
	}
}

// eventServers starts the reference and the candidate on copies of seed.
func eventServers(t *testing.T, seed string) (ref, cand *appServer) {
	t.Helper()
	refTool, candTool := appTools(t)
	start := func(tool string) *appServer {
		data := filepath.Join(t.TempDir(), "data")
		copyTree(t, seed, data)
		return startAppIn(t, tool, data, "api")
	}
	return start(refTool), start(candTool)
}

// upgrade builds a WebSocket handshake for the events route with the token in the
// subprotocol, the page's Origin and no Authorization header. extra lines are added as
// in req ("-Name" removes a default header).
func upgrade(target string, extra ...string) string {
	lines := []string{"-Authorization", "-Connection"}
	for _, d := range []string{"Connection: Upgrade", "Upgrade: websocket", "Sec-WebSocket-Version: 13",
		"Sec-WebSocket-Key: " + wsKey, "Sec-WebSocket-Protocol: orchestra, orchestra.token.{token}", "Origin: {origin}"} {
		name, _, _ := strings.Cut(d, ":")
		removed := false
		for _, e := range extra {
			removed = removed || e == "-"+name
		}
		if !removed {
			lines = append(lines, d)
		}
	}
	for _, e := range extra {
		if !strings.HasPrefix(e, "-") || e == "-Host" {
			lines = append(lines, e)
		}
	}
	return req("GET", target, lines...)
}

// wsClient is the client side of one connection.
type wsClient struct {
	conn net.Conn
	r    *bufio.Reader
}

// dial sends raw and reads the response head. On a 101 the connection stays open and
// is returned; otherwise it is closed and the client is nil.
func (s *appServer) dial(t *testing.T, raw string) (appExchange, *wsClient) {
	t.Helper()
	conn, err := net.DialTimeout("tcp4", fmt.Sprintf("127.0.0.1:%d", s.port), appRequestLimit)
	if err != nil {
		t.Fatal(err)
	}
	return s.handshake(t, conn, raw)
}

func (s *appServer) handshake(t *testing.T, conn net.Conn, raw string) (appExchange, *wsClient) {
	t.Helper()
	conn.SetDeadline(time.Now().Add(appRequestLimit))
	if _, err := io.WriteString(conn, s.fill(raw)); err != nil {
		t.Fatal(err)
	}
	reader := bufio.NewReader(conn)
	resp, err := http.ReadResponse(reader, &http.Request{Method: "GET"})
	if err != nil {
		conn.Close()
		return appExchange{Status: "no response: " + errText(err)}, nil
	}
	ex := appExchange{Status: resp.Status, Transfer: resp.TransferEncoding}
	port := strconv.Itoa(s.port)
	for name, values := range resp.Header {
		if name == "Date" {
			ex.Date = true
			continue
		}
		for _, v := range values {
			ex.Headers = append(ex.Headers, name+": "+hidePort(v, port))
		}
	}
	sort.Strings(ex.Headers)
	if resp.StatusCode != http.StatusSwitchingProtocols {
		body, _ := io.ReadAll(resp.Body)
		ex.Body = string(body)
		conn.Close()
		return ex, nil
	}
	conn.SetDeadline(time.Time{})
	return ex, &wsClient{conn: conn, r: reader}
}

// wsFrame is one frame as the client saw it.
type wsFrame struct {
	Fin     bool
	Op      byte
	Masked  bool
	Payload string
}

func (f wsFrame) String() string {
	text := f.Payload
	if f.Op == opClose && len(text) >= 2 {
		text = fmt.Sprintf("%d %q", binary.BigEndian.Uint16([]byte(text)), text[2:])
	} else {
		text = timestampPattern.ReplaceAllString(text, `"timestamp": T`)
		if len(text) > 300 {
			text = fmt.Sprintf("%s... (%d bytes)", text[:300], len(f.Payload))
		}
	}
	return fmt.Sprintf("fin=%v op=%d masked=%v %s", f.Fin, f.Op, f.Masked, text)
}

// read reads one frame. A closed connection is io.EOF (or a reset); a timeout is a
// net.Error.
func (c *wsClient) read(limit time.Duration) (wsFrame, error) {
	c.conn.SetReadDeadline(time.Now().Add(limit))
	var head [2]byte
	if _, err := io.ReadFull(c.r, head[:]); err != nil {
		return wsFrame{}, err
	}
	f := wsFrame{Fin: head[0]&0x80 != 0, Op: head[0] & 0x0f, Masked: head[1]&0x80 != 0}
	n := uint64(head[1] & 0x7f)
	switch n {
	case 126:
		var b [2]byte
		if _, err := io.ReadFull(c.r, b[:]); err != nil {
			return f, err
		}
		n = uint64(binary.BigEndian.Uint16(b[:]))
	case 127:
		var b [8]byte
		if _, err := io.ReadFull(c.r, b[:]); err != nil {
			return f, err
		}
		n = binary.BigEndian.Uint64(b[:])
	}
	if f.Masked {
		var key [4]byte
		if _, err := io.ReadFull(c.r, key[:]); err != nil {
			return f, err
		}
	}
	if n > 64<<20 {
		return f, fmt.Errorf("frame of %d bytes", n)
	}
	payload := make([]byte, n)
	if _, err := io.ReadFull(c.r, payload); err != nil {
		return f, err
	}
	f.Payload = string(payload)
	return f, nil
}

// write sends one masked client frame (first is the first byte: FIN, RSV and opcode).
func (c *wsClient) write(first byte, payload []byte) error {
	key := [4]byte{0x37, 0xfa, 0x21, 0x3d}
	frame := []byte{first}
	switch n := len(payload); {
	case n < 126:
		frame = append(frame, 0x80|byte(n))
	case n < 1<<16:
		frame = append(frame, 0x80|126, byte(n>>8), byte(n))
	default:
		frame = append(frame, 0x80|127)
		frame = binary.BigEndian.AppendUint64(frame, uint64(n))
	}
	frame = append(frame, key[:]...)
	for i, b := range payload {
		frame = append(frame, b^key[i%4])
	}
	c.conn.SetWriteDeadline(time.Now().Add(appRequestLimit))
	_, err := c.conn.Write(frame)
	return err
}

func closePayload(code uint16, reason string) []byte {
	return append(binary.BigEndian.AppendUint16(nil, code), reason...)
}

// outcome describes a read result: the frame, or how the connection ended.
func outcome(f wsFrame, err error) string {
	if err == nil {
		return f.String()
	}
	var ne net.Error
	switch {
	case errors.As(err, &ne) && ne.Timeout():
		return "no frame (timeout)"
	case errors.Is(err, io.EOF), errors.Is(err, io.ErrUnexpectedEOF), errors.Is(err, syscall.ECONNRESET),
		errors.Is(err, syscall.ECONNABORTED), isReset(err):
		return "connection closed"
	}
	return "read error: " + err.Error()
}

// isReset is a reset that the syscall errors above don't name (Windows' WSAECONNRESET).
func isReset(err error) bool {
	var op *net.OpError
	return errors.As(err, &op) && strings.Contains(op.Err.Error(), "forcibly closed")
}

// readUntil reads frames until one is a text frame whose seq is seq (or a non-text
// frame, or an error) and returns them all, described.
func (c *wsClient) readUntil(seq int) []string {
	var seen []string
	want := fmt.Sprintf(`"seq": %d,`, seq)
	for {
		f, err := c.read(wsFrameLimit)
		seen = append(seen, outcome(f, err))
		if err != nil || f.Op != opText || strings.Contains(f.Payload, want) {
			return seen
		}
	}
}

// seqOf is the "seq" of a frame's payload, or -1.
var seqPattern = regexp.MustCompile(`"seq": (\d+),`)

func seqOf(payload string) int {
	m := seqPattern.FindStringSubmatch(payload)
	if m == nil {
		return -1
	}
	n, _ := strconv.Atoi(m[1])
	return n
}

// publish publishes event on the tool and returns its seq.
func (s *appServer) publish(t *testing.T, sid, event string) int {
	t.Helper()
	answer := s.command(t, "publish "+sid+" "+event)
	seq, err := strconv.Atoi(strings.TrimPrefix(answer, "published "))
	if err != nil {
		t.Fatalf("%s: publish answered %q", s.tool, answer)
	}
	return seq
}

// compareLists reports the first step where two descriptions differ.
func compareLists(t *testing.T, name string, want, got []string) {
	t.Helper()
	if strings.Join(want, "\n") == strings.Join(got, "\n") {
		return
	}
	n := len(want)
	if len(got) > n {
		n = len(got)
	}
	for i := 0; i < n; i++ {
		var w, g string
		if i < len(want) {
			w = want[i]
		}
		if i < len(got) {
			g = got[i]
		}
		if w != g {
			t.Errorf("%s: step %d of %d/%d differs\n    reference %s\n    candidate %s", name, i+1, len(want), len(got), w, g)
			return
		}
	}
}

// both runs f on the reference and the candidate at the same time and returns what
// each saw.
func both(ref, cand *appServer, f func(s *appServer) []string) (want, got []string) {
	var wg sync.WaitGroup
	wg.Add(2)
	go func() { defer wg.Done(); want = f(ref) }()
	go func() { defer wg.Done(); got = f(cand) }()
	wg.Wait()
	return want, got
}

// TestAppEventsHandshakeMatches compares the answers to WebSocket handshakes on the
// events route that are refused or accepted, on a session that exists.
func TestAppEventsHandshakeMatches(t *testing.T) {
	seed, ids := seededSessions(t)
	r, k := eventServers(t, seed)
	sid := ids[0]
	p := "/api/sessions/" + sid + "/events"
	refused := []appCase{
		c("after not a number", "GET", upgrade(p+"?after=x", "Connection: close")),
		c("after empty", "GET", upgrade(p+"?after=", "Connection: close")),
		c("after negative", "GET", upgrade(p+"?after=-1", "Connection: close")),
		c("after beyond the journal", "GET", upgrade(p+"?after=999999", "Connection: close")),
		c("after too large for int64", "GET", upgrade(p+"?after=9223372036854775808", "Connection: close")),
		c("after with a space", "GET", upgrade(p+"?after=%201", "Connection: close")),
		c("after +1 (a space)", "GET", upgrade(p+"?after=+1", "Connection: close")),
		c("after with a fraction", "GET", upgrade(p+"?after=1.0", "Connection: close")),
		c("after with an underscore", "GET", upgrade(p+"?after=1_0", "Connection: close")),
		c("second after is bad", "GET", upgrade(p+"?after=1&after=x", "Connection: close")),
		c("first after is bad", "GET", upgrade(p+"?after=x&after=1", "Connection: close")),
		c("semicolon before after", "GET", upgrade(p+"?x=1;y&after=x", "Connection: close")),
		c("bad escape before after", "GET", upgrade(p+"?%zz=1&after=x", "Connection: close")),
		c("unknown session", "GET", upgrade("/api/sessions/missing/events", "Connection: close")),
		c("escaped unknown session", "GET", upgrade("/api/sessions/%2e%2e/events", "Connection: close")),
		c("POST", "POST", "POST"+strings.TrimPrefix(upgrade(p, "Connection: close"), "GET")),
		c("HEAD", "HEAD", "HEAD"+strings.TrimPrefix(upgrade(p, "Connection: close"), "GET")),
		c("PUT", "PUT", "PUT"+strings.TrimPrefix(upgrade(p, "Connection: close"), "GET")),
		c("HTTP/1.0", "GET", strings.Replace(upgrade(p), "HTTP/1.1", "HTTP/1.0", 1)),
		c("no version", "GET", upgrade(p, "Connection: close", "-Sec-WebSocket-Version")),
		c("version 12", "GET", upgrade(p, "Connection: close", "-Sec-WebSocket-Version", "Sec-WebSocket-Version: 12")),
		c("version 13 twice, 12 first", "GET", upgrade(p, "Connection: close", "-Sec-WebSocket-Version", "Sec-WebSocket-Version: 12", "Sec-WebSocket-Version: 13")),
		c("no key", "GET", upgrade(p, "Connection: close", "-Sec-WebSocket-Key")),
		c("two keys", "GET", upgrade(p, "Connection: close", "Sec-WebSocket-Key: "+wsKey)),
		c("key not base64", "GET", upgrade(p, "Connection: close", "-Sec-WebSocket-Key", "Sec-WebSocket-Key: not base64 at all!")),
		c("key of 15 bytes", "GET", upgrade(p, "Connection: close", "-Sec-WebSocket-Key", "Sec-WebSocket-Key: AAAAAAAAAAAAAAAAAAAA")),
		c("key without padding", "GET", upgrade(p, "Connection: close", "-Sec-WebSocket-Key", "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ")),
		c("key with a quote and a tab", "GET", upgrade(p, "Connection: close", "-Sec-WebSocket-Key", "Sec-WebSocket-Key: a\"b\tc\\d")),
		c("key with non-ASCII bytes", "GET", upgrade(p, "Connection: close", "-Sec-WebSocket-Key", "Sec-WebSocket-Key: k\xe9y\xff")),
		c("empty key", "GET", upgrade(p, "Connection: close", "-Sec-WebSocket-Key", "Sec-WebSocket-Key: ")),
		c("no token", "GET", upgrade(p, "Connection: close", "-Sec-WebSocket-Protocol", "Sec-WebSocket-Protocol: orchestra")),
		c("token without orchestra", "GET", upgrade(p, "Connection: close", "-Sec-WebSocket-Protocol", "Sec-WebSocket-Protocol: orchestra.token.{token}")),
		c("plain GET on events", "GET", req("GET", p)),
		c("plain GET on events with after", "GET", req("GET", p+"?after=0")),
	}
	for _, tc := range refused {
		want, got := r.send(t, tc.method, tc.raw), k.send(t, tc.method, tc.raw)
		if os.Getenv(showTextEnv) == "1" {
			t.Logf("%s: %+v", tc.name, want)
		}
		if diff := compareExchange(want, got); diff != "" {
			t.Errorf("%s: %s", tc.name, diff)
		}
	}
	accepted := []appCase{
		c("subprotocol token", "GET", upgrade(p)),
		c("after 0", "GET", upgrade(p+"?after=0")),
		c("after escaped plus", "GET", upgrade(p+"?after=%2B1")),
		c("after after 10001 other parameters", "GET", upgrade(p+"?"+strings.Repeat("a=1&", 10001)+"after=1")),
		c("key with no-break spaces around", "GET", upgrade(p, "-Sec-WebSocket-Key", "Sec-WebSocket-Key:  "+wsKey+" ")),
		c("after escaped", "GET", upgrade(p+"?after=%32")),
		c("after twice, first good", "GET", upgrade(p+"?after=1&after=x")),
		c("after with semicolon pair", "GET", upgrade(p+"?a;b=1&after=1")),
		c("bearer, no subprotocol", "GET", upgrade(p, "-Sec-WebSocket-Protocol", "Authorization: Bearer {token}")),
		c("bearer, upper-case subprotocol", "GET", upgrade(p, "-Sec-WebSocket-Protocol", "Authorization: Bearer {token}", "Sec-WebSocket-Protocol: x, ORCHESTRA")),
		c("bearer, other subprotocols", "GET", upgrade(p, "-Sec-WebSocket-Protocol", "Authorization: Bearer {token}", "Sec-WebSocket-Protocol: x, y")),
		c("subprotocol token first", "GET", upgrade(p, "-Sec-WebSocket-Protocol", "Sec-WebSocket-Protocol: orchestra.token.{token}, orchestra")),
		c("compression offered", "GET", upgrade(p, "Sec-WebSocket-Extensions: permessage-deflate; client_max_window_bits")),
		c("key with spaces around", "GET", upgrade(p, "-Sec-WebSocket-Key", "Sec-WebSocket-Key:   "+wsKey+"  ")),
		c("other key", "GET", upgrade(p, "-Sec-WebSocket-Key", "Sec-WebSocket-Key: AQIDBAUGBwgJCgsMDQ4PEA==")),
		c("upper-case upgrade headers", "GET", upgrade(p, "-Connection", "Connection: keep-alive, UPGRADE", "-Upgrade", "Upgrade: WEBSOCKET")),
		c("Connection close and upgrade", "GET", upgrade(p, "Connection: close")),
	}
	for _, tc := range accepted {
		want, wc := r.dial(t, tc.raw)
		got, gc := k.dial(t, tc.raw)
		if os.Getenv(showTextEnv) == "1" {
			t.Logf("%s: %+v", tc.name, want)
		}
		if diff := compareExchange(want, got); diff != "" {
			t.Errorf("%s: %s", tc.name, diff)
		}
		for _, conn := range []*wsClient{wc, gc} {
			if conn != nil {
				conn.conn.Close()
			}
		}
	}
}

// TestAppEventsReplayAndLiveMatch compares replayed and live frames.
func TestAppEventsReplayAndLiveMatch(t *testing.T) {
	seed, ids := seededSessions(t)
	r, k := eventServers(t, seed)
	for _, sid := range ids {
		for _, after := range []string{"", "?after=0", "?after=1", "?after=2", "?after=3"} {
			name := sid + after
			want, got := both(r, k, func(s *appServer) []string {
				ex, conn := s.dial(t, upgrade("/api/sessions/"+sid+"/events"+after))
				seen := []string{ex.Status}
				if conn == nil {
					return append(seen, ex.Body)
				}
				defer conn.conn.Close()
				// Everything stored is replayed first, then the live marker follows.
				marker := s.publish(t, sid, `{"type":"parity.marker","text":"live <&> é"}`)
				return append(seen, conn.readUntil(marker)...)
			})
			compareLists(t, name, want, got)
		}
	}
}

// TestAppEventsReplayCrossesPages replays more than one store page (1000 events).
func TestAppEventsReplayCrossesPages(t *testing.T) {
	seed, ids := seededSessions(t)
	r, k := eventServers(t, seed)
	sid := ids[0]
	want, got := both(r, k, func(s *appServer) []string {
		answer := s.command(t, "flood "+sid+" 1003 3")
		last, err := strconv.Atoi(strings.TrimPrefix(answer, "flooded "))
		if err != nil {
			return []string{"flood: " + answer}
		}
		ex, conn := s.dial(t, upgrade("/api/sessions/"+sid+"/events?after=2"))
		if conn == nil {
			return []string{ex.Status, ex.Body}
		}
		defer conn.conn.Close()
		return conn.readUntil(last)
	})
	compareLists(t, "replay over pages", want, got)
}

// TestAppEventsClientFramesMatch compares the answers to what a client may send:
// pings, messages (ignored), close frames and a message over the read limit.
func TestAppEventsClientFramesMatch(t *testing.T) {
	seed, ids := seededSessions(t)
	r, k := eventServers(t, seed)
	sid := ids[0]
	type step func(s *appServer, c *wsClient) []string
	marker := func(s *appServer, c *wsClient) []string {
		return c.readUntil(s.publish(t, sid, `{"type":"parity.marker"}`))
	}
	send := func(first byte, payload []byte) step {
		return func(s *appServer, c *wsClient) []string {
			if err := c.write(first, payload); err != nil {
				return []string{"write: " + err.Error()}
			}
			return nil
		}
	}
	next := func(s *appServer, c *wsClient) []string {
		f, err := c.read(wsFrameLimit)
		return []string{outcome(f, err)}
	}
	cases := []struct {
		name  string
		steps []step
	}{
		{"ping", []step{send(0x80|opPing, []byte("are you there")), next, marker}},
		{"empty ping", []step{send(0x80|opPing, nil), next, marker}},
		{"unsolicited pong", []step{send(0x80|opPong, []byte("p")), marker}},
		{"text message", []step{send(0x80|opText, []byte("hello")), marker}},
		{"binary message", []step{send(0x80|opBin, []byte{0, 1, 2}), marker}},
		{"fragmented message", []step{send(opText, []byte("a")), send(0x80, []byte("b")), marker}},
		{"message at the read limit", []step{send(0x80|opBin, make([]byte, 32768)), marker}},
		{"message over the read limit", []step{send(0x80|opBin, make([]byte, 32769)), next, next}},
		{"fragments at the read limit", []step{send(opBin, make([]byte, 16384)), send(0x80, make([]byte, 16384)), marker}},
		{"fragments over the read limit", []step{send(opBin, make([]byte, 16384)), send(0x80, make([]byte, 16385)), next, next}},
		{"close 1000", []step{send(0x80|opClose, closePayload(1000, "bye")), next, next}},
		{"close 4000", []step{send(0x80|opClose, closePayload(4000, "")), next, next}},
		{"close without a code", []step{send(0x80|opClose, nil), next, next}},
		{"connection dropped", []step{func(s *appServer, c *wsClient) []string {
			c.conn.Close()
			return nil
		}}},
	}
	for _, tc := range cases {
		want, got := both(r, k, func(s *appServer) []string {
			ex, conn := s.dial(t, upgrade("/api/sessions/"+sid+"/events?after=0"))
			if conn == nil {
				return []string{ex.Status, ex.Body}
			}
			defer conn.conn.Close()
			// Read the replay first.
			seen := marker(s, conn)
			seen = seen[len(seen)-1:]
			for _, st := range tc.steps {
				seen = append(seen, st(s, conn)...)
			}
			return seen
		})
		compareLists(t, tc.name, want, got)
	}
}

// writeUnmasked sends one frame without a mask, which a server must refuse.
func (c *wsClient) writeUnmasked(first byte, payload []byte) error {
	frame := append([]byte{first, byte(len(payload))}, payload...)
	c.conn.SetWriteDeadline(time.Now().Add(appRequestLimit))
	_, err := c.conn.Write(frame)
	return err
}

// pendingProtocolErrors are the candidate's measured answers to client protocol
// errors where it differs from Go (docs/rust/PORTING.md, "Pending owner approval").
// A case listed here passes when the candidate matches the reference or gives exactly
// this answer; anything else fails, so a change on either side is noticed.
var pendingProtocolErrors = map[string]string{
	// tungstenite answers an invalid close code itself, with its own reason.
	"close with code 999":  `fin=true op=8 masked=false 1002 "Protocol violation" / connection closed`,
	"close with code 1005": `fin=true op=8 masked=false 1002 "Protocol violation" / connection closed`,
	// tungstenite reports these as errors; the server sends no close frame.
	"close with a one-byte payload": "connection closed",
	"close reason not UTF-8":        "connection closed",
	"text not UTF-8":                "connection closed",
	"reserved opcode 3":             "connection closed",
	"reserved bit 1 set":            "connection closed",
	"fragmented ping":               "connection closed",
	"ping over 125 bytes":           "connection closed",
	"continuation first":            "connection closed",
}

// TestAppEventsClientProtocolErrorsMatch sends frames that break RFC 6455 and compares
// how each server ends the connection: the close frame it sends, if any, then whether
// the connection closes.
func TestAppEventsClientProtocolErrorsMatch(t *testing.T) {
	seed, ids := seededSessions(t)
	r, k := eventServers(t, seed)
	sid := ids[0]
	cases := []struct {
		name  string
		first byte
		data  []byte
	}{
		{"close with code 999", 0x80 | opClose, closePayload(999, "")},
		{"close with code 1005", 0x80 | opClose, closePayload(1005, "")},
		{"close with a one-byte payload", 0x80 | opClose, []byte{3}},
		{"close reason not UTF-8", 0x80 | opClose, closePayload(1000, "\xff")},
		{"text not UTF-8", 0x80 | opText, []byte("\xff\xfe")},
		{"reserved opcode 3", 0x80 | 3, nil},
		{"reserved bit 1 set", 0x80 | 0x40 | opText, []byte("x")},
		{"fragmented ping", opPing, []byte("x")},
		{"ping over 125 bytes", 0x80 | opPing, make([]byte, 126)},
		{"continuation first", 0x80, []byte("x")},
		{"unmasked frame", 0, nil},
	}
	for _, tc := range cases {
		want, got := both(r, k, func(s *appServer) []string {
			ex, conn := s.dial(t, upgrade("/api/sessions/"+sid+"/events?after=0"))
			if conn == nil {
				return []string{ex.Status, ex.Body}
			}
			defer conn.conn.Close()
			seen := conn.readUntil(s.publish(t, sid, `{"type":"parity.marker"}`))
			seen = seen[len(seen)-1:]
			var err error
			if tc.name == "unmasked frame" {
				err = conn.writeUnmasked(0x80|opText, []byte("x"))
			} else {
				err = conn.write(tc.first, tc.data)
			}
			if err != nil {
				return append(seen, "write: "+err.Error())
			}
			for i := 0; i < 2; i++ {
				f, err := conn.read(wsFrameLimit)
				seen = append(seen, outcome(f, err))
				if err != nil {
					break
				}
			}
			return seen
		})
		if os.Getenv(showTextEnv) == "1" {
			t.Logf("%s:\n    reference %q\n    candidate %q", tc.name, want, got)
		}
		// The answer after the marker frame.
		answer := strings.Join(got[min(1, len(got)):], " / ")
		if pending, ok := pendingProtocolErrors[tc.name]; ok && strings.Join(got, "\n") != strings.Join(want, "\n") {
			if answer != pending {
				t.Errorf("%s: candidate %q, neither the reference %q nor the pending answer %q", tc.name, got, want, pending)
			}
			continue
		}
		compareLists(t, tc.name, want, got)
	}
}

// TestAppEventsStayOpenWhenIdle checks that an accepted WebSocket has no read
// deadline: with no client traffic for longer than ReadHeaderTimeout (10 s), it still
// receives live events.
func TestAppEventsStayOpenWhenIdle(t *testing.T) {
	seed, ids := seededSessions(t)
	r, k := eventServers(t, seed)
	sid := ids[0]
	want, got := both(r, k, func(s *appServer) []string {
		ex, conn := s.dial(t, upgrade("/api/sessions/"+sid+"/events?after=0"))
		if conn == nil {
			return []string{ex.Status, ex.Body}
		}
		defer conn.conn.Close()
		first := conn.readUntil(s.publish(t, sid, `{"type":"parity.marker"}`))
		seen := first[len(first)-1:]
		time.Sleep(readHeaderLimit + 3*time.Second)
		return append(seen, conn.readUntil(s.publish(t, sid, `{"type":"parity.after-idle"}`))...)
	})
	compareLists(t, "idle socket", want, got)
	if len(want) < 2 || !strings.Contains(want[len(want)-1], "parity.after-idle") {
		t.Errorf("reference did not deliver after the idle time: %q", want)
	}
}

// TestAppEventsShutdownClosesWithTryAgainLater stops each tool while a client is
// connected: the client gets close 1013 "Reconnect with last received seq".
func TestAppEventsShutdownClosesWithTryAgainLater(t *testing.T) {
	seed, ids := seededSessions(t)
	r, k := eventServers(t, seed)
	sid := ids[0]
	want, got := both(r, k, func(s *appServer) []string {
		ex, conn := s.dial(t, upgrade("/api/sessions/"+sid+"/events"))
		if conn == nil {
			return []string{ex.Status, ex.Body}
		}
		defer conn.conn.Close()
		first := conn.readUntil(s.publish(t, sid, `{"type":"parity.marker"}`))
		seen := first[len(first)-1:]
		stopped := make(chan struct{})
		go func() { s.stdin.Close(); <-s.stopped; close(stopped) }()
		f, err := conn.read(wsFrameLimit)
		seen = append(seen, outcome(f, err))
		if err == nil && f.Op == opClose {
			// Answer the close; the server then closes the connection.
			conn.write(0x80|opClose, []byte(f.Payload))
			f, err = conn.read(wsFrameLimit)
			seen = append(seen, outcome(f, err))
		}
		select {
		case <-stopped:
			seen = append(seen, "tool stopped")
		case <-time.After(appStartLimit):
			seen = append(seen, "tool still running")
		}
		return seen
	})
	compareLists(t, "shutdown", want, got)
}

// liveSettle is how long the slow-subscriber test waits after the marker for the
// stream's last (empty) journal read, so that it is live before the flood.
const liveSettle = time.Second

// TestAppEventsSlowSubscriberIsClosed floods a client that doesn't read: once more
// than 128 events wait for it, the server closes it with 1013, and it can then replay
// what it missed from its last received seq.
func TestAppEventsSlowSubscriberIsClosed(t *testing.T) {
	seed, ids := seededSessions(t)
	r, k := eventServers(t, seed)
	sid := ids[0]
	// 32 MiB: more than the socket buffers between the two (Windows loopback ones too)
	// and the 128 queued records together.
	const count, size = 1000, 32 << 10
	want, got := both(r, k, func(s *appServer) []string {
		ex, conn := s.dial(t, upgrade("/api/sessions/"+sid+"/events"))
		if conn == nil {
			return []string{ex.Status, ex.Body}
		}
		defer conn.conn.Close()
		// The stream must be live before the flood: a subscriber still replaying reads
		// new records from the journal and is never behind. The marker can arrive as the
		// last record of a replay page; the stream then needs one more (empty) page read
		// before it goes live, and under a loaded machine the flood could start first.
		// Neither program reports when a stream goes live, so give that read time to
		// finish: the same wait for both programs.
		first := conn.readUntil(s.publish(t, sid, `{"type":"parity.marker"}`))
		time.Sleep(liveSettle)
		seen := first[len(first)-1:]
		last := seqOf(first[len(first)-1])
		answer := s.command(t, fmt.Sprintf("flood %s %d %d", sid, count, size))
		final, err := strconv.Atoi(strings.TrimPrefix(answer, "flooded "))
		if err != nil {
			return append(seen, "flood: "+answer)
		}
		// Now read: frames that made it, in order, then the close.
		gap := false
		for {
			f, err := conn.read(wsFrameLimit)
			if err != nil || f.Op != opText {
				seen = append(seen, outcome(f, err))
				break
			}
			seq := seqOf(f.Payload)
			if seq != last+1 {
				gap = true
			}
			last = seq
		}
		seen = append(seen, fmt.Sprintf("frames in order: %v; all delivered: %v", !gap, last == final))
		// Reconnect after the last frame received: the rest is replayed.
		ex, again := s.dial(t, upgrade(fmt.Sprintf("/api/sessions/%s/events?after=%d", sid, last)))
		if again == nil {
			return append(seen, ex.Status, ex.Body)
		}
		defer again.conn.Close()
		rest := again.readUntil(final)
		next := last + 1
		ordered := true
		for _, frame := range rest {
			if seqOf(frame) != next {
				ordered = false
			}
			next++
		}
		return append(seen, fmt.Sprintf("replayed the rest in order: %v", ordered))
	})
	compareLists(t, "slow subscriber", want, got)
	if len(want) < 3 || !strings.Contains(strings.Join(want, "\n"), "1013") {
		t.Errorf("the reference did not close the slow client with 1013: %q", want)
	}
}

// pingFloodLimit is the most a client may write in pings whose pongs it never reads
// before the server must stop reading. The socket buffers between the two hold much
// less.
const pingFloodLimit = 64 << 20

// TestAppEventsPingFloodIsBounded sends pings without reading the pongs. coder/websocket
// writes each pong from its read loop with a 5 s limit, so it stops reading once a pong
// can't be written, then closes the connection without a close frame. The candidate
// must do the same rather than read on and queue pongs without end.
func TestAppEventsPingFloodIsBounded(t *testing.T) {
	seed, ids := seededSessions(t)
	r, k := eventServers(t, seed)
	sid := ids[0]
	ping := append([]byte{0x80 | opPing, 0x80 | 125, 0x37, 0xfa, 0x21, 0x3d}, make([]byte, 125)...)
	var batch []byte
	for i := 0; i < 64; i++ {
		batch = append(batch, ping...)
	}
	want, got := both(r, k, func(s *appServer) []string {
		ex, conn := s.dial(t, upgrade("/api/sessions/"+sid+"/events"))
		if conn == nil {
			return []string{ex.Status, ex.Body}
		}
		defer conn.conn.Close()
		first := conn.readUntil(s.publish(t, sid, `{"type":"parity.marker"}`))
		seen := first[len(first)-1:]
		written, blocked := 0, false
		for written <= pingFloodLimit {
			conn.conn.SetWriteDeadline(time.Now().Add(2 * time.Second))
			n, err := conn.conn.Write(batch)
			written += n
			if err != nil {
				var ne net.Error
				blocked = errors.As(err, &ne) && ne.Timeout()
				if !blocked {
					seen = append(seen, "write: "+err.Error())
				}
				break
			}
		}
		t.Logf("%s: the client wrote %d bytes of pings before the server stopped reading", s.tool, written)
		seen = append(seen, fmt.Sprintf("server stopped reading: %v", blocked))
		// Past the 5 s for the pong: only pongs are left to read, then the end.
		time.Sleep(7 * time.Second)
		pongs := 0
		for {
			f, err := conn.read(wsFrameLimit)
			if err == nil && f.Op == opPong {
				pongs++
				continue
			}
			seen = append(seen, outcome(f, err))
			break
		}
		t.Logf("%s: %d pongs were waiting", s.tool, pongs)
		return seen
	})
	compareLists(t, "ping flood", want, got)
	if len(want) < 3 || want[1] != "server stopped reading: true" || want[2] != "connection closed" {
		t.Errorf("the reference did not stop reading and close: %q", want)
	}
}
