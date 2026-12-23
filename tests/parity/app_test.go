package parity

import (
	"bufio"
	"bytes"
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
	"testing"
	"time"
)

// App tools run the local app server with the real code of one language (see
// apptool/main.go). Set this to the full path of a candidate tool (the Rust
// crates/orchestra/examples/app_tool.rs) to compare it with the Go tool. Without it,
// the Go tool is compared with itself.
const candidateAppEnv = "PARITY_CANDIDATE_APP"

// appToken is a made-up launch token. It is never a real one.
const appToken = "parity-launch-token-not-a-real-secret-0123"

const (
	// appStartLimit is the longest a tool may take to print its port and nonces.
	appStartLimit = 60 * time.Second
	// appRequestLimit is the longest one request may take.
	appRequestLimit = 20 * time.Second
	// readHeaderLimit is Go's ReadHeaderTimeout in internal/app/launcher.go.
	readHeaderLimit = 10 * time.Second
)

func appTools(t *testing.T) (ref, cand string) {
	t.Helper()
	ref = filepath.Join(t.TempDir(), exeName("apptool"))
	if err := buildAppTool(ref); err != nil {
		t.Fatal(err)
	}
	cand = ref
	if path := os.Getenv(candidateAppEnv); path != "" {
		if !filepath.IsAbs(path) {
			t.Fatalf("%s must be a full path, got %q", candidateAppEnv, path)
		}
		cand = path
	}
	return ref, cand
}

// buildAppTool builds the Go app tool; extra goes to go build (such as -overlay).
func buildAppTool(out string, extra ...string) error {
	args := append([]string{"build", "-p", "2", "-o", out}, extra...)
	cmd := exec.Command("go", append(args, "./tests/parity/apptool")...)
	cmd.Dir = filepath.Join("..", "..")
	if text, err := cmd.CombinedOutput(); err != nil {
		return fmt.Errorf("go build apptool: %v\n%s", err, text)
	}
	return nil
}

// appServer is one running app tool.
type appServer struct {
	tool    string
	data    string // the data folder the tool was started on
	port    int
	nonces  []string
	stdin   io.WriteCloser
	lines   chan string // the tool's stdout after the nonces
	stopped chan struct{}
	exitErr error // set before stopped closes
	stderr  *bytes.Buffer
}

func startApp(t *testing.T, tool string, args ...string) *appServer {
	t.Helper()
	return startAppIn(t, tool, filepath.Join(t.TempDir(), "data"), args...)
}

// startAppIn starts a tool on the data folder data.
func startAppIn(t *testing.T, tool, data string, args ...string) *appServer {
	t.Helper()
	cmd := exec.Command(tool, append([]string{data}, args...)...)
	stdin, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	s := &appServer{tool: filepath.Base(tool), data: data, stdin: stdin, stopped: make(chan struct{}),
		stderr: &bytes.Buffer{}, lines: make(chan string, 64)}
	cmd.Stderr = s.stderr
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	go func() {
		s.exitErr = cmd.Wait()
		close(s.stopped)
	}()
	t.Cleanup(func() {
		stdin.Close()
		select {
		case <-s.stopped:
			if s.exitErr != nil {
				t.Errorf("%s exited with %v: %s", s.tool, s.exitErr, s.stderr)
			}
		case <-time.After(appStartLimit):
			cmd.Process.Kill()
			t.Errorf("%s did not stop when stdin closed", s.tool)
		}
	})
	if _, err := io.WriteString(stdin, appToken+"\n"); err != nil {
		t.Fatal(err)
	}
	go func() {
		scanner := bufio.NewScanner(stdout)
		// A journal line can hold a long prompt (app_turns_test.go).
		scanner.Buffer(nil, 4<<20)
		for scanner.Scan() {
			s.lines <- scanner.Text()
		}
		close(s.lines)
	}()
	deadline := time.After(appStartLimit)
	for len(s.nonces) < 4 {
		select {
		case line, ok := <-s.lines:
			if !ok {
				t.Fatalf("%s stopped before it was ready: %s", s.tool, s.stderr)
			}
			kind, value, _ := strings.Cut(line, " ")
			switch kind {
			case "ready":
				if s.port, err = strconv.Atoi(value); err != nil {
					t.Fatalf("ready line %q", line)
				}
			case "nonce":
				s.nonces = append(s.nonces, value)
			default:
				t.Fatalf("%s printed %q", s.tool, line)
			}
		case <-deadline:
			t.Fatalf("%s was not ready within %s", s.tool, appStartLimit)
		}
	}
	return s
}

// command sends one stdin command to the tool and returns its one-line answer.
func (s *appServer) command(t *testing.T, line string) string {
	t.Helper()
	if _, err := io.WriteString(s.stdin, line+"\n"); err != nil {
		t.Fatalf("%s: %v", s.tool, err)
	}
	select {
	case answer, ok := <-s.lines:
		if !ok {
			t.Fatalf("%s stopped: %s", s.tool, s.stderr)
		}
		return answer
	case <-time.After(appStartLimit):
		t.Fatalf("%s did not answer %q", s.tool, line)
	}
	return ""
}

// stop closes the tool's stdin, which stops its server, and waits until it exits.
func (s *appServer) stop(t *testing.T) {
	t.Helper()
	s.stdin.Close()
	select {
	case <-s.stopped:
	case <-time.After(appStartLimit):
		t.Fatalf("%s did not stop when stdin closed", s.tool)
	}
}

// fill turns a request template into bytes for one server: {host}, {origin}, {port},
// {token} and {nonce0}..{nonce3}. Lines end with CRLF unless the template has its own.
func (s *appServer) fill(template string) string {
	host := fmt.Sprintf("127.0.0.1:%d", s.port)
	r := strings.NewReplacer("{host}", host, "{origin}", "http://"+host, "{port}", strconv.Itoa(s.port),
		"{token}", appToken, "{nonce0}", s.nonces[0], "{nonce1}", s.nonces[1], "{nonce2}", s.nonces[2],
		"{nonce3}", s.nonces[3])
	return r.Replace(template)
}

// appExchange is what a client could see of one response, normalized.
type appExchange struct {
	Status   string
	Headers  []string // "Name: value", sorted, without Date
	Transfer []string
	Body     string
	Closed   bool // the server closed the connection after the response
	Date     bool // a Date header was sent (its value always differs)
}

var boundaryPattern = regexp.MustCompile(`boundary=([0-9a-f]{60})`)

// hidePort replaces the server's port with {port} where a response echoes a host
// ("127.0.0.1:<port>", "localhost:<port>"): only after a colon and not followed by
// another digit. A bare replace would also hit numbers that merely contain the port's
// digits, such as 33554432 in the UI bundle or a Content-Length, and make the two
// servers' bodies differ only because their random ports differ.
func hidePort(text, port string) string {
	var b strings.Builder
	for {
		i := strings.Index(text, ":"+port)
		if i < 0 {
			b.WriteString(text)
			return b.String()
		}
		end := i + 1 + len(port)
		b.WriteString(text[:i+1])
		if end < len(text) && text[end] >= '0' && text[end] <= '9' {
			b.WriteString(port)
		} else {
			b.WriteString("{port}")
		}
		text = text[end:]
	}
}

func (s *appServer) send(t *testing.T, method, raw string) appExchange {
	t.Helper()
	conn, err := net.DialTimeout("tcp4", fmt.Sprintf("127.0.0.1:%d", s.port), appRequestLimit)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	conn.SetDeadline(time.Now().Add(appRequestLimit))
	if _, err := io.WriteString(conn, s.fill(raw)); err != nil {
		t.Fatal(err)
	}
	reader := bufio.NewReader(conn)
	resp, err := http.ReadResponse(reader, &http.Request{Method: method})
	if err != nil {
		return appExchange{Status: "no response: " + errText(err)}
	}
	body, err := io.ReadAll(resp.Body)
	resp.Body.Close()
	if err != nil {
		t.Fatalf("reading the body: %v", err)
	}
	port := strconv.Itoa(s.port)
	norm := func(text string) string {
		text = hidePort(text, port)
		if m := boundaryPattern.FindStringSubmatch(resp.Header.Get("Content-Type")); m != nil {
			text = strings.ReplaceAll(text, m[1], "{boundary}")
		}
		return text
	}
	ex := appExchange{Status: resp.Status, Transfer: resp.TransferEncoding, Body: norm(string(body))}
	for name, values := range resp.Header {
		if name == "Date" {
			ex.Date = true
			continue
		}
		for _, v := range values {
			ex.Headers = append(ex.Headers, name+": "+norm(v))
		}
	}
	sort.Strings(ex.Headers)
	// After the response the server must close the connection (every request asks it
	// to, or is one Go closes after). A second read sees EOF or a reset.
	if _, err := reader.ReadByte(); err != nil {
		ex.Closed = true
	}
	return ex
}

func errText(err error) string {
	if errors.Is(err, io.EOF) || errors.Is(err, io.ErrUnexpectedEOF) {
		return "connection closed"
	}
	var ne net.Error
	if errors.As(err, &ne) && ne.Timeout() {
		return "timeout"
	}
	return "error"
}

// req builds a request template: the method and target, Host, the bearer token and
// Connection: close, then the extra header lines and the body. An extra line
// "-Name" removes a default header.
func req(method, target string, extra ...string) string {
	return reqBody(method, target, "", extra...)
}

func reqBody(method, target, body string, extra ...string) string {
	defaults := []string{"Host: {host}", "Authorization: Bearer {token}", "Connection: close"}
	var lines []string
	for _, d := range defaults {
		name, _, _ := strings.Cut(d, ":")
		removed := false
		for _, e := range extra {
			if e == "-"+name {
				removed = true
			}
		}
		if !removed {
			lines = append(lines, d)
		}
	}
	for _, e := range extra {
		if !strings.HasPrefix(e, "-") {
			lines = append(lines, e)
		}
	}
	if body != "" {
		lines = append(lines, "Content-Length: "+strconv.Itoa(len(body)))
	}
	return method + " " + target + " HTTP/1.1\r\n" + strings.Join(lines, "\r\n") + "\r\n\r\n" + body
}

func jsonBody(method, target, body string, extra ...string) string {
	return reqBody(method, target, body, append([]string{"Content-Type: application/json"}, extra...)...)
}

type appCase struct {
	name, method, raw string
}

func c(name, method, raw string) appCase { return appCase{name, method, raw} }

// uiAsset is the name of the built UI's script ("js") or style sheet ("css"), read from
// the embedded index.html.
func uiAsset(t *testing.T, kind string) string {
	t.Helper()
	index, err := os.ReadFile(filepath.Join("..", "..", "internal", "webui", "dist", "index.html"))
	if err != nil {
		t.Fatal(err)
	}
	m := regexp.MustCompile(`/assets/[A-Za-z0-9_.-]+\.` + kind + `\b`).Find(index)
	if m == nil {
		t.Fatalf("index.html names no .%s file", kind)
	}
	return string(m)
}

// securityCases are the Host, Origin, forwarding and token checks, on a route that
// needs a token.
func securityCases() []appCase {
	const p = "/api/capabilities"
	return []appCase{
		c("good token", "GET", req("GET", p)),
		c("HEAD", "HEAD", req("HEAD", p)),
		c("no token", "GET", req("GET", p, "-Authorization")),
		c("wrong token", "GET", req("GET", p, "-Authorization", "Authorization: Bearer wrong")),
		c("empty bearer", "GET", req("GET", p, "-Authorization", "Authorization: Bearer ")),
		c("lower-case bearer", "GET", req("GET", p, "-Authorization", "Authorization: bearer {token}")),
		c("token plus a character", "GET", req("GET", p, "-Authorization", "Authorization: Bearer {token}x")),
		c("token prefix", "GET", req("GET", p, "-Authorization", "Authorization: Bearer parity-launch-token")),
		c("two spaces", "GET", req("GET", p, "-Authorization", "Authorization: Bearer  {token}")),
		c("trailing spaces", "GET", req("GET", p, "-Authorization", "Authorization: Bearer {token}   ")),
		c("trailing tab", "GET", req("GET", p, "-Authorization", "Authorization: Bearer {token}\t")),
		c("leading spaces", "GET", req("GET", p, "-Authorization", "Authorization:    Bearer {token}")),
		c("duplicate authorization", "GET", req("GET", p, "Authorization: Bearer {token}")),
		c("two tokens in one header", "GET", req("GET", p, "-Authorization", "Authorization: Bearer {token}, Bearer {token}")),
		c("non-ASCII token byte", "GET", req("GET", p, "-Authorization", "Authorization: Bearer {token}\xe9")),
		c("query token", "GET", req("GET", p+"?token={token}", "-Authorization")),
		c("Basic auth", "GET", req("GET", p, "-Authorization", "Authorization: Basic {token}")),
		c("token in subprotocol on plain HTTP", "GET", req("GET", p, "-Authorization", "Sec-WebSocket-Protocol: orchestra, orchestra.token.{token}")),
		c("foreign host", "GET", req("GET", p, "-Host", "Host: evil.test")),
		c("localhost host", "GET", req("GET", p, "-Host", "Host: localhost:{port}")),
		c("other port", "GET", req("GET", p, "-Host", "Host: 127.0.0.1:1")),
		c("host without port", "GET", req("GET", p, "-Host", "Host: 127.0.0.1")),
		c("host with a dot", "GET", req("GET", p, "-Host", "Host: 127.0.0.1:{port}.")),
		c("empty host", "GET", req("GET", p, "-Host", "Host: ")),
		c("missing host", "GET", req("GET", p, "-Host")),
		c("two hosts", "GET", req("GET", p, "Host: {host}")),
		c("malformed host", "GET", req("GET", p, "-Host", "Host: 127.0.0.1:{port}/x")),
		c("HTTP/1.0 without host", "GET", "GET "+p+" HTTP/1.0\r\nAuthorization: Bearer {token}\r\n\r\n"),
		c("HTTP/1.0 with host", "GET", "GET "+p+" HTTP/1.0\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\n\r\n"),
		c("absolute target, foreign Host", "GET", req("GET", "http://{host}"+p, "-Host", "Host: evil.test")),
		c("absolute target, foreign authority", "GET", req("GET", "http://evil.test"+p)),
		c("exact origin", "GET", req("GET", p, "Origin: {origin}")),
		c("foreign origin", "GET", req("GET", p, "Origin: https://evil.test")),
		c("null origin", "GET", req("GET", p, "Origin: null")),
		c("origin with slash", "GET", req("GET", p, "Origin: {origin}/")),
		c("https origin", "GET", req("GET", p, "Origin: https://{host}")),
		c("empty origin", "GET", req("GET", p, "Origin: ")),
		c("duplicate exact origin", "GET", req("GET", p, "Origin: {origin}", "Origin: {origin}")),
		c("lower-case origin header", "GET", req("GET", p, "origin: {origin}")),
		c("Forwarded", "GET", req("GET", p, "Forwarded: host=evil.test")),
		c("X-Forwarded-For", "GET", req("GET", p, "X-Forwarded-For: 127.0.0.1")),
		c("X-Forwarded-Host", "GET", req("GET", p, "X-Forwarded-Host: {host}")),
		c("lower-case x-forwarded-proto", "GET", req("GET", p, "x-forwarded-proto: http")),
		c("empty X-Forwarded-", "GET", req("GET", p, "X-Forwarded-: x")),
		c("X-Forwarded without dash", "GET", req("GET", p, "X-Forwarded: x")),
		c("Forwarded without token", "GET", req("GET", p, "-Authorization", "Forwarded: for=x")),
		c("foreign host without token", "GET", req("GET", p, "-Authorization", "-Host", "Host: evil.test")),
	}
}

// routeCases are routing, methods, the JSON endpoints and the request checks Go's
// server makes before the handler.
func routeCases() []appCase {
	return []appCase{
		c("capabilities", "GET", req("GET", "/api/capabilities")),
		c("capabilities with query", "GET", req("GET", "/api/capabilities?x=1&y")),
		c("capabilities DELETE", "DELETE", req("DELETE", "/api/capabilities")),
		c("capabilities lower-case get", "get", req("get", "/api/capabilities")),
		c("capabilities trailing slash", "GET", req("GET", "/api/capabilities/")),
		c("capabilities double slash", "GET", req("GET", "//api/capabilities")),
		c("capabilities upper case", "GET", req("GET", "/API/capabilities")),
		c("escaped capabilities", "GET", req("GET", "/api/%63apabilities")),
		c("bad escape", "GET", req("GET", "/api/%zz")),
		c("short escape", "GET", req("GET", "/api/%4")),
		c("escaped slash", "GET", req("GET", "/api/sessions/a%2Fb/cancel")),
		c("settings POST", "POST", req("POST", "/api/settings")),
		c("folders/pick GET", "GET", req("GET", "/api/folders/pick")),
		c("projects DELETE", "DELETE", req("DELETE", "/api/projects")),
		c("players POST", "POST", req("POST", "/api/players")),
		c("sessions PUT", "PUT", req("PUT", "/api/projects/p/sessions")),
		c("search POST", "POST", req("POST", "/api/projects/p/search")),
		c("runs DELETE", "DELETE", req("DELETE", "/api/projects/p/runs")),
		c("run POST", "POST", req("POST", "/api/runs/r")),
		c("run cancel GET", "GET", req("GET", "/api/runs/r/cancel")),
		c("run other action", "POST", req("POST", "/api/runs/r/stop")),
		c("session messages GET", "GET", req("GET", "/api/sessions/s/messages")),
		c("session cancel GET", "GET", req("GET", "/api/sessions/s/cancel")),
		c("session attachment POST", "POST", req("POST", "/api/sessions/s/attachments/a")),
		c("session review PUT", "PUT", req("PUT", "/api/sessions/s/review")),
		c("session diff POST", "POST", req("POST", "/api/sessions/s/diff")),
		c("session permission GET", "GET", req("GET", "/api/sessions/s/permissions/p")),
		c("session events over HTTP", "GET", req("GET", "/api/sessions/s/events")),
		c("session unknown", "GET", req("GET", "/api/sessions/s/unknown")),
		c("session too short", "GET", req("GET", "/api/sessions/s")),
		c("empty session id", "POST", req("POST", "/api/sessions//cancel")),
		c("empty project id", "GET", req("GET", "/api/projects//sessions")),
		c("unknown API", "GET", req("GET", "/api/nothing")),
		c("unknown route", "GET", req("GET", "/nothing")),
		c("index.html", "GET", req("GET", "/index.html")),
		c("settings", "GET", req("GET", "/api/settings")),
		c("settings HEAD", "HEAD", req("HEAD", "/api/settings")),
		c("settings PUT permission", "PUT", jsonBody("PUT", "/api/settings", `{"permission":"read-only"}`)),
		c("settings after PUT", "GET", req("GET", "/api/settings")),
		c("settings PUT both", "PUT", jsonBody("PUT", "/api/settings", `{"default_player":"claude","permission":"full"}`)),
		c("settings PUT empty", "PUT", jsonBody("PUT", "/api/settings", `{}`)),
		c("settings PUT key", "PUT", jsonBody("PUT", "/api/settings", `{"api_key":"do-not-store"}`)),
		c("settings PUT list", "PUT", jsonBody("PUT", "/api/settings", `{"permission":[]}`)),
		c("settings PUT object player", "PUT", jsonBody("PUT", "/api/settings", `{"default_player":{}}`)),
		c("settings PUT unknown player", "PUT", jsonBody("PUT", "/api/settings", `{"default_player":"nobody"}`)),
		c("settings PUT null", "PUT", jsonBody("PUT", "/api/settings", `{"permission":null}`)),
		c("settings PUT duplicate key", "PUT", jsonBody("PUT", "/api/settings", `{"permission":"x","permission":"edit"}`)),
		c("settings PUT array", "PUT", jsonBody("PUT", "/api/settings", `[1]`)),
		c("settings PUT not JSON", "PUT", jsonBody("PUT", "/api/settings", `not-json`)),
		c("settings PUT trailing data", "PUT", jsonBody("PUT", "/api/settings", `{} {}`)),
		c("settings PUT bad UTF-8", "PUT", jsonBody("PUT", "/api/settings", "{\"permission\":\"\xff\"}")),
		c("settings PUT huge number", "PUT", jsonBody("PUT", "/api/settings", `{"permission":1e400}`)),
		c("settings PUT empty body", "PUT", reqBody("PUT", "/api/settings", "", "Content-Type: application/json", "Content-Length: 0")),
		c("settings PUT text/plain", "PUT", reqBody("PUT", "/api/settings", `{"permission":"edit"}`, "Content-Type: text/plain")),
		c("settings PUT no content type", "PUT", reqBody("PUT", "/api/settings", `{"permission":"edit"}`)),
		c("settings PUT edit", "PUT", jsonBody("PUT", "/api/settings", `{"permission":"edit"}`, "-Connection", "Connection: close", "X-Note: charset")),
		c("settings PUT json with charset", "PUT", reqBody("PUT", "/api/settings", `{"permission":"edit"}`, "Content-Type: application/json; charset=utf-8")),
		c("settings PUT upper-case type", "PUT", reqBody("PUT", "/api/settings", `{"permission":"edit"}`, "Content-Type: Application/JSON")),
		c("settings PUT spaced type", "PUT", reqBody("PUT", "/api/settings", `{"permission":"edit"}`, "Content-Type: application/json ;x")),
		c("settings PUT oversized", "PUT", jsonBody("PUT", "/api/settings", `{"permission":"`+strings.Repeat("x", 1100000)+`"}`)),
		c("settings PUT at the limit", "PUT", jsonBody("PUT", "/api/settings", `{"permission":"`+strings.Repeat("x", 1048576-17)+`"}`)),
		c("settings PUT chunked", "PUT", "PUT /api/settings HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n6\r\n{\"perm\r\n13\r\nission\":\"edit\"}\r\n0\r\n\r\n"),
		c("settings PUT HTML", "PUT", jsonBody("PUT", "/api/settings", `{"permission":"<edit>"}`)),
		c("Expect: something", "GET", req("GET", "/api/capabilities", "Expect: something")),
		c("Expect: 100-continue", "PUT", jsonBody("PUT", "/api/settings", `{"permission":"edit"}`, "Expect: 100-continue")),
		c("OPTIONS *", "OPTIONS", req("OPTIONS", "*")),
		c("OPTIONS * without token", "OPTIONS", req("OPTIONS", "*", "-Authorization", "-Host", "Host: evil.test")),
		c("OPTIONS route", "OPTIONS", req("OPTIONS", "/api/capabilities")),
		// CONNECT with an authority: Go's justAuthority uses it as the host.
		c("CONNECT authority", "CONNECT", req("CONNECT", "{host}", "-Authorization", "-Host")),
		c("CONNECT authority with token", "CONNECT", req("CONNECT", "{host}", "-Host")),
		c("CONNECT foreign authority", "CONNECT", req("CONNECT", "evil.test:80", "-Host")),
		c("unknown method", "BREW", req("BREW", "/api/capabilities")),
		c("websocket to events", "GET", req("GET", "/api/sessions/s/events", "-Authorization", "Connection: Upgrade", "Upgrade: websocket", "Sec-WebSocket-Version: 13", "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==", "Sec-WebSocket-Protocol: orchestra, orchestra.token.{token}")),
		c("websocket with bearer", "GET", req("GET", "/api/sessions/s/events", "Connection: Upgrade", "Upgrade: websocket", "Sec-WebSocket-Version: 13", "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==")),
		c("websocket elsewhere", "GET", req("GET", "/api/capabilities", "Connection: Upgrade", "Upgrade: websocket")),
		c("websocket without token", "GET", req("GET", "/api/sessions/s/events", "-Authorization", "Connection: Upgrade", "Upgrade: websocket")),
		c("websocket token only", "GET", req("GET", "/api/sessions/s/events", "-Authorization", "Connection: Upgrade", "Upgrade: websocket", "Sec-WebSocket-Protocol: orchestra.token.{token}")),
		c("websocket two tokens", "GET", req("GET", "/api/sessions/s/events", "-Authorization", "Connection: Upgrade", "Upgrade: websocket", "Sec-WebSocket-Protocol: orchestra, orchestra.token.{token}, orchestra.token.x")),
		c("websocket two protocol headers", "GET", req("GET", "/api/sessions/s/events", "-Authorization", "Connection: Upgrade", "Upgrade: websocket", "Sec-WebSocket-Protocol: orchestra", "Sec-WebSocket-Protocol: orchestra.token.{token}")),
		c("websocket foreign origin", "GET", req("GET", "/api/sessions/s/events", "Origin: https://evil.test", "Connection: Upgrade", "Upgrade: websocket")),
		c("websocket upper case", "GET", req("GET", "/api/sessions/s/events", "-Connection", "Connection: keep-alive, UPGRADE", "Upgrade: WebSocket")),
		c("websocket long s", "GET", req("GET", "/api/sessions/s/events", "-Connection", "Connection: Upgrade", "Upgrade: webÅ¿ocket")),
		c("websocket only upgrade header", "GET", req("GET", "/api/capabilities", "Upgrade: websocket")),
		c("public route with upgrade", "GET", req("GET", "/", "-Authorization", "Connection: Upgrade", "Upgrade: websocket")),
	}
}

// uiCases need the UI server: the public shell, assets, Range and the nonce exchange.
func uiCases(asset, css string) []appCase {
	return []appCase{
		c("shell", "GET", req("GET", "/", "-Authorization")),
		c("shell HEAD", "HEAD", req("HEAD", "/", "-Authorization")),
		c("shell with token", "GET", req("GET", "/")),
		c("shell with wrong token", "GET", req("GET", "/", "-Authorization", "Authorization: Bearer wrong")),
		c("shell POST", "POST", req("POST", "/", "-Authorization")),
		c("shell POST with token", "POST", req("POST", "/")),
		c("shell foreign host", "GET", req("GET", "/", "-Authorization", "-Host", "Host: evil.test")),
		c("shell foreign origin", "GET", req("GET", "/", "-Authorization", "Origin: https://evil.test")),
		c("shell query", "GET", req("GET", "/?x=1", "-Authorization")),
		c("asset", "GET", req("GET", asset, "-Authorization")),
		c("asset HEAD", "HEAD", req("HEAD", asset, "-Authorization")),
		c("asset POST", "POST", req("POST", asset, "-Authorization")),
		c("asset POST with token", "POST", req("POST", asset)),
		c("asset range", "GET", req("GET", asset, "-Authorization", "Range: bytes=0-9")),
		c("asset suffix range", "GET", req("GET", asset, "-Authorization", "Range: bytes=-5")),
		c("asset open range", "GET", req("GET", asset, "-Authorization", "Range: bytes=400000-")),
		c("asset two ranges", "GET", req("GET", asset, "-Authorization", "Range: bytes=0-4,10-14")),
		c("asset bad range", "GET", req("GET", asset, "-Authorization", "Range: bytes=x")),
		c("asset range past the end", "GET", req("GET", asset, "-Authorization", "Range: bytes=99999999-")),
		c("asset reversed range", "GET", req("GET", asset, "-Authorization", "Range: bytes=9-0")),
		c("asset huge ranges", "GET", req("GET", asset, "-Authorization", "Range: bytes=0-,0-")),
		c("asset items range", "GET", req("GET", asset, "-Authorization", "Range: items=0-9")),
		c("asset range HEAD", "HEAD", req("HEAD", asset, "-Authorization", "Range: bytes=0-9")),
		c("asset If-Range", "GET", req("GET", asset, "-Authorization", "Range: bytes=0-9", `If-Range: "x"`)),
		c("asset If-Range date", "GET", req("GET", asset, "-Authorization", "Range: bytes=0-9", "If-Range: Mon, 02 Jan 2006 15:04:05 GMT")),
		c("asset If-None-Match star", "GET", req("GET", asset, "-Authorization", "If-None-Match: *")),
		c("asset If-None-Match tag", "GET", req("GET", asset, "-Authorization", `If-None-Match: "x"`)),
		c("asset If-Match tag", "GET", req("GET", asset, "-Authorization", `If-Match: "x"`)),
		c("asset If-Match star", "GET", req("GET", asset, "-Authorization", "If-Match: *")),
		c("asset If-Match junk", "GET", req("GET", asset, "-Authorization", "If-Match: junk")),
		c("asset If-Modified-Since", "GET", req("GET", asset, "-Authorization", "If-Modified-Since: Mon, 02 Jan 2026 15:04:05 GMT")),
		c("asset If-Unmodified-Since", "GET", req("GET", asset, "-Authorization", "If-Unmodified-Since: Mon, 02 Jan 2006 15:04:05 GMT")),
		c("css", "GET", req("GET", css, "-Authorization", "Range: bytes=0-15")),
		c("missing asset", "GET", req("GET", "/assets/missing.js", "-Authorization")),
		c("assets folder", "GET", req("GET", "/assets/", "-Authorization")),
		c("assets without slash", "GET", req("GET", "/assets", "-Authorization")),
		c("asset dot-dot", "GET", req("GET", "/assets/../orchestra.db", "-Authorization")),
		c("asset escaped dot-dot", "GET", req("GET", "/assets/%2e%2e/index.html", "-Authorization")),
		c("asset dot", "GET", req("GET", "/assets/./x.js", "-Authorization")),
		c("asset double slash", "GET", req("GET", "/assets//x.js", "-Authorization")),
		c("asset backslash", "GET", req("GET", `/assets/..\index.html`, "-Authorization")),
		c("asset escaped backslash", "GET", req("GET", "/assets/%5c..%5cindex.html", "-Authorization")),
		c("asset NUL", "GET", req("GET", "/assets/%00.js", "-Authorization")),
		c("asset non-UTF-8", "GET", req("GET", "/assets/%ff.js", "-Authorization")),
		c("bootstrap without origin", "POST", jsonBody("POST", "/api/bootstrap", `{"nonce":"{nonce0}"}`, "-Authorization")),
		c("bootstrap foreign origin", "POST", jsonBody("POST", "/api/bootstrap", `{"nonce":"{nonce0}"}`, "-Authorization", "Origin: https://foreign.example")),
		c("bootstrap oversized", "POST", jsonBody("POST", "/api/bootstrap", `{"nonce":"{nonce0}","padding":"`+strings.Repeat("x", 1200)+`"}`, "-Authorization", "Origin: {origin}")),
		c("bootstrap extra field", "POST", jsonBody("POST", "/api/bootstrap", `{"nonce":"{nonce0}","x":1}`, "-Authorization", "Origin: {origin}")),
		c("bootstrap text/plain", "POST", reqBody("POST", "/api/bootstrap", `{"nonce":"{nonce0}"}`, "-Authorization", "Origin: {origin}", "Content-Type: text/plain")),
		c("bootstrap", "POST", jsonBody("POST", "/api/bootstrap", `{"nonce":"{nonce0}"}`, "-Authorization", "Origin: {origin}")),
		c("bootstrap replay", "POST", jsonBody("POST", "/api/bootstrap", `{"nonce":"{nonce0}"}`, "-Authorization", "Origin: {origin}")),
		c("bootstrap with token", "POST", jsonBody("POST", "/api/bootstrap", `{"nonce":"{nonce1}"}`, "Origin: {origin}")),
		c("bootstrap short nonce", "POST", jsonBody("POST", "/api/bootstrap", `{"nonce":"short"}`, "-Authorization", "Origin: {origin}")),
		c("bootstrap long nonce", "POST", jsonBody("POST", "/api/bootstrap", `{"nonce":"`+strings.Repeat("x", 129)+`"}`, "-Authorization", "Origin: {origin}")),
		c("bootstrap number nonce", "POST", jsonBody("POST", "/api/bootstrap", `{"nonce":5}`, "-Authorization", "Origin: {origin}")),
		c("bootstrap null nonce", "POST", jsonBody("POST", "/api/bootstrap", `{"nonce":null}`, "-Authorization", "Origin: {origin}")),
		c("bootstrap no nonce", "POST", jsonBody("POST", "/api/bootstrap", `{}`, "-Authorization", "Origin: {origin}")),
		c("bootstrap not JSON", "POST", jsonBody("POST", "/api/bootstrap", `nonce`, "-Authorization", "Origin: {origin}")),
		c("bootstrap GET", "GET", req("GET", "/api/bootstrap?nonce=x", "-Authorization")),
		c("bootstrap GET with token", "GET", req("GET", "/api/bootstrap")),
		c("bootstrap second nonce", "POST", jsonBody("POST", "/api/bootstrap", `{"nonce":"{nonce2}"}`, "-Authorization", "Origin: {origin}")),
		c("pick", "POST", jsonBody("POST", "/api/folders/pick", `{}`)),
		c("pick without token", "POST", jsonBody("POST", "/api/folders/pick", `{}`, "-Authorization")),
		c("pick extra field", "POST", jsonBody("POST", "/api/folders/pick", `{"x":1}`)),
		c("pick without body", "POST", req("POST", "/api/folders/pick")),
	}
}

// apiCases need the API-only server: no UI routes and no folder picker.
func apiCases(asset string) []appCase {
	return []appCase{
		c("shell", "GET", req("GET", "/", "-Authorization")),
		c("shell with token", "GET", req("GET", "/")),
		c("asset with token", "GET", req("GET", asset)),
		c("bootstrap with token", "POST", jsonBody("POST", "/api/bootstrap", `{"nonce":"{nonce0}"}`, "Origin: {origin}")),
		c("bootstrap without token", "POST", jsonBody("POST", "/api/bootstrap", `{"nonce":"{nonce0}"}`, "-Authorization", "Origin: {origin}")),
		c("capabilities", "GET", req("GET", "/api/capabilities")),
		c("pick", "POST", jsonBody("POST", "/api/folders/pick", `{}`)),
		c("pick bad body", "POST", jsonBody("POST", "/api/folders/pick", `[]`)),
	}
}

// TestAppServerMatches sends the same requests to the reference and candidate app
// servers, one at a time and in the same order, and compares what a client sees:
// status, headers (except Date), body and whether the connection closed.
func TestAppServerMatches(t *testing.T) {
	ref, cand := appTools(t)
	asset := uiAsset(t, "js")
	groups := []struct {
		name  string
		args  []string
		cases []appCase
	}{
		{"ui", []string{"ui", "picker"}, append(append(securityCases(), routeCases()...), uiCases(asset, uiAsset(t, "css"))...)},
		{"api", []string{"api"}, append(securityCases(), apiCases(asset)...)},
	}
	for _, g := range groups {
		t.Run(g.name, func(t *testing.T) {
			t.Parallel()
			r, k := startApp(t, ref, g.args...), startApp(t, cand, g.args...)
			for _, tc := range g.cases {
				want, got := r.send(t, tc.method, tc.raw), k.send(t, tc.method, tc.raw)
				if diff := compareExchange(want, got); diff != "" {
					t.Errorf("%s: %s", tc.name, diff)
				}
			}
		})
	}
}

func compareExchange(want, got appExchange) string {
	got = allowApprovedDifferences(want, got)
	var diffs []string
	if want.Status != got.Status {
		diffs = append(diffs, fmt.Sprintf("status %q, candidate %q", want.Status, got.Status))
	}
	if strings.Join(want.Headers, "\n") != strings.Join(got.Headers, "\n") {
		diffs = append(diffs, fmt.Sprintf("headers\n    reference %q\n    candidate %q", want.Headers, got.Headers))
	}
	if strings.Join(want.Transfer, ",") != strings.Join(got.Transfer, ",") {
		diffs = append(diffs, fmt.Sprintf("transfer coding %q, candidate %q", want.Transfer, got.Transfer))
	}
	if want.Body != got.Body {
		diffs = append(diffs, fmt.Sprintf("body (%d bytes, candidate %d) %s", len(want.Body), len(got.Body), firstDifference(want.Body, got.Body)))
	}
	if want.Closed != got.Closed {
		diffs = append(diffs, fmt.Sprintf("closed %v, candidate %v", want.Closed, got.Closed))
	}
	if want.Date != got.Date {
		diffs = append(diffs, fmt.Sprintf("Date header sent %v, candidate %v", want.Date, got.Date))
	}
	return strings.Join(diffs, "; ")
}

// approvedReasons are the only status lines whose reason text may differ: hyper writes
// the standard texts where Go writes its own (owner, 2026-12-09, PR 3A; see
// docs/rust/PORTING.md, "Status line reason phrases"). Reference status, then the
// candidate's.
var approvedReasons = map[string]string{
	"413 Request Entity Too Large":                  "413 Payload Too Large",
	"416 Requested Range Not Satisfiable":           "416 Range Not Satisfiable",
	"400 Bad Request: missing required Host header": "400 Bad Request",
	"400 Bad Request: malformed Host header":        "400 Bad Request",
}

// allowApprovedDifferences returns got with exactly the two differences the owner
// approved on 2026-12-09 (PR 3A) put back to the reference's form, and nothing else:
//
//  1. the reason text of a status line listed in approvedReasons;
//  2. on Go's own early 400 answers only (no Date, no Content-Length, connection
//     closed: Go writes them before any handler runs), a candidate's Date header and a
//     Content-Length equal to its body's length (see docs/rust/PORTING.md, "Framing of
//     Go's early 400 answers").
//
// Any other difference, including a wrong Content-Length, stays and fails the test.
func allowApprovedDifferences(want, got appExchange) appExchange {
	if reason, ok := approvedReasons[want.Status]; ok && got.Status == reason {
		got.Status = want.Status
	}
	earlyGo400 := strings.HasPrefix(want.Status, "400 Bad Request") && !want.Date && want.Closed &&
		!hasPrefix(want.Headers, "Content-Length: ")
	if !earlyGo400 {
		return got
	}
	got.Date = false
	length := fmt.Sprintf("Content-Length: %d", len(got.Body))
	kept := []string{}
	for _, h := range got.Headers {
		if h != length {
			kept = append(kept, h)
		}
	}
	got.Headers = kept
	return got
}

// TestAppAllowedDifferencesAreNarrow checks that compareExchange forgives only the two
// approved differences and still reports every other one.
func TestAppAllowedDifferencesAreNarrow(t *testing.T) {
	early := appExchange{Status: "400 Bad Request: malformed Host header", Body: "400 Bad Request: malformed Host header",
		Headers: []string{"Content-Type: text/plain; charset=utf-8"}, Closed: true}
	hyperEarly := early
	hyperEarly.Status, hyperEarly.Date = "400 Bad Request", true
	hyperEarly.Headers = []string{"Content-Length: 38", "Content-Type: text/plain; charset=utf-8"}
	big := appExchange{Status: "413 Request Entity Too Large", Body: "{}", Date: true,
		Headers: []string{"Content-Length: 2", "Content-Type: application/json"}, Closed: true}
	hyperBig := big
	hyperBig.Status = "413 Payload Too Large"
	normal := appExchange{Status: "200 OK", Body: "x", Date: true, Headers: []string{"Content-Length: 1"}, Closed: true}
	for name, pair := range map[string][2]appExchange{"early 400": {early, hyperEarly}, "413 text": {big, hyperBig}} {
		if diff := compareExchange(pair[0], pair[1]); diff != "" {
			t.Errorf("%s should be allowed: %s", name, diff)
		}
	}
	mutate := func(base appExchange, f func(*appExchange)) appExchange {
		base.Headers = append([]string(nil), base.Headers...)
		f(&base)
		return base
	}
	refused := map[string][2]appExchange{
		"wrong early length": {early, mutate(hyperEarly, func(e *appExchange) { e.Headers[0] = "Content-Length: 37" })},
		"early extra header": {early, mutate(hyperEarly, func(e *appExchange) { e.Headers = append(e.Headers, "X-Extra: 1") })},
		"early not closed":   {early, mutate(hyperEarly, func(e *appExchange) { e.Closed = false })},
		"early other text":   {early, mutate(hyperEarly, func(e *appExchange) { e.Status = "400 Bad" })},
		"early other body":   {early, mutate(hyperEarly, func(e *appExchange) { e.Body = "x" })},
		"413 other code":     {big, mutate(hyperBig, func(e *appExchange) { e.Status = "400 Payload Too Large" })},
		"other reason":       {normal, mutate(normal, func(e *appExchange) { e.Status = "200 Fine" })},
		"Date missing":       {normal, mutate(normal, func(e *appExchange) { e.Date = false })},
		"length on normal":   {normal, mutate(normal, func(e *appExchange) { e.Headers = nil })},
	}
	for name, pair := range refused {
		if compareExchange(pair[0], pair[1]) == "" {
			t.Errorf("%s was not reported", name)
		}
	}
}

func hasPrefix(list []string, prefix string) bool {
	for _, item := range list {
		if strings.HasPrefix(item, prefix) {
			return true
		}
	}
	return false
}

func firstDifference(a, b string) string {
	i := 0
	for i < len(a) && i < len(b) && a[i] == b[i] {
		i++
	}
	if os.Getenv(showTextEnv) != "1" && (len(a) > 400 || len(b) > 400) {
		return fmt.Sprintf("first difference at byte %d", i)
	}
	return fmt.Sprintf("\n    reference %q\n    candidate %q", a, b)
}

// TestAppServerStopsSlowHeaders checks ReadHeaderTimeout: a client that never finishes
// its request head is disconnected after about 10 seconds, without a response, by
// both servers. A client that finished its head keeps the connection while idle.
func TestAppServerStopsSlowHeaders(t *testing.T) {
	ref, cand := appTools(t)
	for _, tool := range []struct{ name, path string }{{"reference", ref}, {"candidate", cand}} {
		t.Run(tool.name, func(t *testing.T) {
			t.Parallel()
			s := startApp(t, tool.path, "api")
			type result struct {
				elapsed time.Duration
				data    string
				err     error
			}
			slow := func(prefix string) chan result {
				out := make(chan result, 1)
				go func() {
					conn, err := net.Dial("tcp4", fmt.Sprintf("127.0.0.1:%d", s.port))
					if err != nil {
						out <- result{err: err}
						return
					}
					defer conn.Close()
					start := time.Now()
					io.WriteString(conn, s.fill(prefix))
					conn.SetReadDeadline(start.Add(readHeaderLimit + 10*time.Second))
					data, err := io.ReadAll(conn)
					out <- result{time.Since(start), string(data), err}
				}()
				return out
			}
			nothing, partial := slow(""), slow("GET /api/capabilities HTTP/1.1\r\nHost: {host}\r\n")
			for name, ch := range map[string]chan result{"nothing sent": nothing, "partial head": partial} {
				r := <-ch
				var ne net.Error
				if errors.As(r.err, &ne) && ne.Timeout() {
					t.Errorf("%s: still open after %s", name, r.elapsed)
					continue
				}
				if r.elapsed < readHeaderLimit-time.Second || r.elapsed > readHeaderLimit+5*time.Second {
					t.Errorf("%s: closed after %s, want about %s", name, r.elapsed, readHeaderLimit)
				}
				if r.data != "" {
					t.Errorf("%s: answered %q", name, r.data)
				}
			}
		})
	}
}

// TestAppServerFragments documents a difference waiting for the owner (see
// docs/rust/PORTING.md, "A #fragment in the request target"): Go keeps a "#..." in
// the request target as part of the path, while hyper drops it before the Rust code
// sees the request. The reference must give Go's measured status; the candidate must
// give the same, or the measured Rust status written next to the case, so any other
// change still fails.
func TestAppServerFragments(t *testing.T) {
	ref, cand := appTools(t)
	cases := []struct {
		name, raw  string
		goStatus   string
		rustStatus string
	}{
		{"API path with a fragment", req("GET", "/api/settings#x"), "404 Not Found", "200 OK"},
		{"shell with a fragment, no token", req("GET", "/#x", "-Authorization"), "401 Unauthorized", "200 OK"},
	}
	r, k := startApp(t, ref, "ui", "picker"), startApp(t, cand, "ui", "picker")
	for _, tc := range cases {
		want, got := r.send(t, "GET", tc.raw), k.send(t, "GET", tc.raw)
		if want.Status != tc.goStatus {
			t.Errorf("%s: reference %q, measured Go %q", tc.name, want.Status, tc.goStatus)
		}
		if got.Status != want.Status && got.Status != tc.rustStatus {
			t.Errorf("%s: candidate %q, want %q or the measured Rust %q", tc.name, got.Status, want.Status, tc.rustStatus)
		}
	}
}

// TestAppServerListensOnlyOnIPv4Loopback checks that nothing answers on the same port
// at the IPv6 loopback address.
func TestAppServerListensOnlyOnIPv4Loopback(t *testing.T) {
	ref, cand := appTools(t)
	for _, tool := range []struct{ name, path string }{{"reference", ref}, {"candidate", cand}} {
		s := startApp(t, tool.path, "api")
		if conn, err := net.DialTimeout("tcp6", fmt.Sprintf("[::1]:%d", s.port), 2*time.Second); err == nil {
			conn.Close()
			t.Errorf("%s: [::1]:%d accepted a connection", tool.name, s.port)
		}
	}
}
