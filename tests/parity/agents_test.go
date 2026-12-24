package parity

import (
	"bytes"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/pem"
	"fmt"
	"io"
	"math/big"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"testing"
	"time"
)

// These tests run the real `doctor` and `models` commands of both programs. All but the last run
// only on Linux, where a test can shut out what must not be reached: PATH holds nothing but made-up
// agents, D-Bus (the keyring) points at a socket that doesn't exist, and openrouter.ai is a
// server in this test, behind a proxy that connects to nothing else.

// shutOut is the environment that both commands get.
func shutOut(root, tools string, more ...string) []string {
	return append(append(environment(root),
		"PATH="+tools,
		"DBUS_SESSION_BUS_ADDRESS=unix:path="+filepath.Join(root, "no-such-bus"),
		"https_proxy=", "http_proxy=", "all_proxy=", "no_proxy=", "HTTP_PROXY=", "ALL_PROXY=", "NO_PROXY=",
		"HTTPS_PROXY=http://127.0.0.1:1"), // last: Windows ignores the case of names
		more...)
}

func onlyOnLinux(t *testing.T) {
	t.Helper()
	if runtime.GOOS != "linux" {
		t.Skip("only on Linux can the real keyring and network be shut out")
	}
}

func runCommand(t *testing.T, program, root string, env []string, args ...string) string {
	t.Helper()
	var stdout, stderr bytes.Buffer
	cmd := exec.Command(program, args...)
	cmd.Dir, cmd.Env, cmd.Stdout, cmd.Stderr, cmd.WaitDelay = root, env, &stdout, &stderr, time.Second
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	timer := time.AfterFunc(stepTimeout, func() { cmd.Process.Kill() })
	defer timer.Stop()
	cmd.Wait()
	return fmt.Sprintf("%s\n%s--- stderr\n%s", cmd.ProcessState, stdout.String(), stderr.String())
}

func TestDoctorMatches(t *testing.T) {
	onlyOnLinux(t)
	ref, cand := program(t, referenceEnv), program(t, candidateEnv)
	const version = `[ "$1" = --version ] && { `
	for name, c := range map[string]struct {
		agents map[string]string // name -> shell script
		want   []string
	}{
		"nothing installed": {nil, []string{"exit status 1", "not installed"}},
		"ready and logged out": {map[string]string{
			"codex":  version + `echo "codex 1.0 é"; echo more; exit 0; }; echo "Logged in"; exit 0`,
			"claude": version + `echo "2 (Claude)"; exit 0; }; echo '{"loggedIn": false}'; exit 0`,
		}, []string{"exit status 0", "codex 1.0", "not logged in"}},
		"broken programs": {map[string]string{
			"codex":  `echo "from stderr" >&2; exit 3`,
			"agy":    version + `exit 0; }`,
			"claude": `exit 1`,
		}, []string{"from stderr", "login not checkable"}},
	} {
		t.Run(name, func(t *testing.T) {
			for _, args := range [][]string{{"doctor"}, {"doctor", "--json"}} {
				shows := func(program string) string {
					root := emptyWorkspace(t)
					tools := filepath.Join(root, "tools")
					if err := os.Mkdir(tools, 0o755); err != nil {
						t.Fatal(err)
					}
					for agent, script := range c.agents {
						if err := os.WriteFile(filepath.Join(tools, agent), []byte("#!/bin/sh\n"+script+"\n"), 0o755); err != nil {
							t.Fatal(err)
						}
					}
					text := runCommand(t, program, root, shutOut(root, tools), args...)
					for _, form := range rootForms(root) {
						text = strings.ReplaceAll(text, form, "<root>")
					}
					return text
				}
				want, got := shows(ref), shows(cand)
				if len(args) == 1 {
					for _, part := range append(c.want, "OpenRouter", "Unable to read the OpenRouter key from the OS keyring.") {
						if !strings.Contains(want, part) {
							t.Fatalf("the reference's result has no %q:\n%s", part, want)
						}
					}
				}
				if got != want {
					t.Errorf("%v:\n%s\nreference:\n%s", args, got, want)
				}
			}
		})
	}
}

// fakeOpenRouter is openrouter.ai for one program, with its own certificate.
type fakeOpenRouter struct {
	proxy, certFile string
	mu              sync.Mutex
	requests        []string
	asked           chan struct{} // gets a value for each request
}

func newFakeOpenRouter(t *testing.T, answer http.HandlerFunc) *fakeOpenRouter {
	t.Helper()
	f := &fakeOpenRouter{asked: make(chan struct{}, 100)}
	note := func(text string) {
		f.mu.Lock()
		f.requests = append(f.requests, text)
		f.mu.Unlock()
	}
	server := httptest.NewUnstartedServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		note(fmt.Sprintf("%s https://%s%s accept %q authorization %q", r.Method, r.Host, r.URL, r.Header["Accept"], r.Header["Authorization"]))
		f.asked <- struct{}{}
		answer(w, r)
	}))
	cert, ca := certificates(t, "openrouter.ai")
	server.TLS = &tls.Config{Certificates: []tls.Certificate{cert}}
	server.StartTLS()
	t.Cleanup(server.Close)
	f.certFile = filepath.Join(t.TempDir(), "ca.pem")
	if err := os.WriteFile(f.certFile, ca, 0o644); err != nil {
		t.Fatal(err)
	}
	proxy := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodConnect || r.Host != "openrouter.ai:443" {
			note("refused: " + r.Method + " " + r.Host)
			http.Error(w, "refused", http.StatusForbidden)
			return
		}
		to, err := net.Dial("tcp", server.Listener.Addr().String())
		if err != nil {
			http.Error(w, "no server", http.StatusBadGateway)
			return
		}
		defer to.Close()
		from, buffered, err := w.(http.Hijacker).Hijack()
		if err != nil {
			return
		}
		defer from.Close()
		io.WriteString(from, "HTTP/1.1 200 OK\r\n\r\n")
		go func() { io.Copy(to, buffered); to.Close() }()
		io.Copy(from, to)
	}))
	t.Cleanup(proxy.Close)
	f.proxy = proxy.URL
	return f
}

// certificates makes a certificate for host, and the authority (PEM) that signed it.
func certificates(t *testing.T, host string) (tls.Certificate, []byte) {
	t.Helper()
	key := func() *ecdsa.PrivateKey {
		k, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
		if err != nil {
			t.Fatal(err)
		}
		return k
	}
	sign := func(c, by *x509.Certificate, k, byKey *ecdsa.PrivateKey) []byte {
		c.NotBefore, c.NotAfter = time.Now().Add(-time.Hour), time.Now().Add(time.Hour)
		der, err := x509.CreateCertificate(rand.Reader, c, by, &k.PublicKey, byKey)
		if err != nil {
			t.Fatal(err)
		}
		return der
	}
	caKey, leafKey := key(), key()
	ca := &x509.Certificate{SerialNumber: big.NewInt(1), Subject: pkix.Name{CommonName: "Parity test CA"},
		IsCA: true, BasicConstraintsValid: true, KeyUsage: x509.KeyUsageCertSign}
	caDER := sign(ca, ca, caKey, caKey)
	leaf := &x509.Certificate{SerialNumber: big.NewInt(2), Subject: pkix.Name{CommonName: host}, DNSNames: []string{host},
		KeyUsage: x509.KeyUsageDigitalSignature, ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth}}
	return tls.Certificate{Certificate: [][]byte{sign(leaf, ca, leafKey, caKey)}, PrivateKey: leafKey},
		pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: caDER})
}

func TestModelsMatch(t *testing.T) {
	onlyOnLinux(t)
	ref, cand := program(t, referenceEnv), program(t, candidateEnv)
	const catalog = `{"data": [
		{"id": "é/one", "name": "<One> & \u2028", "context_length": 8192.0, "price": 1e-7, "nested": {"b": [1, null, true], "a": {}}, "supported_parameters": ["tools", "seed"]},
		{"id": "two", "context_length": null, "supported_parameters": ["tools"]}, {"id": "three", "supported_parameters": ["tools"]},
		{"id": "a-model-with-a-name-that-is-longer-than-the-column-it-is-shown-in", "context_length": {"b": [1, null, true], "a": "x"}, "supported_parameters": ["tools"]},
		{"id": "no tools", "supported_parameters": []}, {"id": 5, "supported_parameters": ["tools"]}, "text"], "more": 1}`
	says := func(status int, body string) http.HandlerFunc {
		return func(w http.ResponseWriter, r *http.Request) { w.WriteHeader(status); io.WriteString(w, body) }
	}
	for name, c := range map[string]struct {
		answer http.HandlerFunc
		want   string
	}{
		"catalog":         {says(200, catalog), "exit status 0"},
		"no models":       {says(200, `{"data": []}`), "exit status 0"},
		"not a catalog":   {says(200, `{"data": {}}`), "Invalid OpenRouter model catalog."},
		"cut off":         {says(200, catalog[:200]), "Invalid OpenRouter model catalog."},
		"refused":         {says(403, `{"error": {"message": "Not for\u001b you"}}`), "exit status 2"},
		"error page":      {says(404, "<html>"), "exit status 2"},
		"another address": {func(w http.ResponseWriter, r *http.Request) { http.Redirect(w, r, "https://elsewhere.invalid/", 302) }, "redirect refused"},
	} {
		t.Run(name, func(t *testing.T) {
			for _, args := range [][]string{{"models"}, {"models", "--json"}} {
				shows := func(program string) string {
					f, root := newFakeOpenRouter(t, c.answer), emptyWorkspace(t)
					text := runCommand(t, program, root, shutOut(root, root, "HTTPS_PROXY="+f.proxy, "SSL_CERT_FILE="+f.certFile), args...)
					f.mu.Lock()
					defer f.mu.Unlock()
					return text + strings.Join(f.requests, "\n")
				}
				want, got := shows(ref), shows(cand)
				if !strings.Contains(want, c.want) || !strings.Contains(want, "GET https://openrouter.ai/api/v1/models") {
					t.Fatalf("the reference did not get to %q:\n%s", c.want, want)
				}
				if got != want {
					t.Errorf("%v:\n%s\nreference:\n%s", args, got, want)
				}
			}
		})
	}
	t.Run("Ctrl+C", func(t *testing.T) {
		shows := func(program string) string {
			ended := make(chan struct{})
			f, root := newFakeOpenRouter(t, func(w http.ResponseWriter, r *http.Request) { <-ended }), emptyWorkspace(t)
			defer close(ended)
			var out bytes.Buffer
			cmd := exec.Command(program, "models")
			cmd.Dir, cmd.Stdout, cmd.Stderr, cmd.WaitDelay = root, &out, &out, time.Second
			cmd.Env = shutOut(root, root, "HTTPS_PROXY="+f.proxy, "SSL_CERT_FILE="+f.certFile)
			if err := cmd.Start(); err != nil {
				t.Fatal(err)
			}
			timer := time.AfterFunc(stepTimeout, func() { cmd.Process.Kill() })
			defer timer.Stop()
			select {
			case <-f.asked:
			case <-time.After(stepTimeout):
				t.Error("no request came")
			}
			cmd.Process.Signal(os.Interrupt)
			cmd.Wait()
			return fmt.Sprintf("%s: %s", cmd.ProcessState, out.String())
		}
		if want, got := shows(ref), shows(cand); got != want || want != "exit status 2: context canceled\n" {
			t.Errorf("%q, reference %q", got, want)
		}
	})
}

// This one also runs on Windows: models reads no key, and the proxy it must use isn't there.
func TestModelsWithoutAConnectionMatches(t *testing.T) {
	ref, cand := program(t, referenceEnv), program(t, candidateEnv)
	for _, args := range [][]string{{"models"}, {"models", "--json"}} {
		shows := func(program string) string {
			root := emptyWorkspace(t)
			return runCommand(t, program, root, shutOut(root, root), args...)
		}
		want, got := shows(ref), shows(cand)
		if !strings.Contains(want, "exit status 2\n--- stderr\n") || !strings.Contains(want, "OpenRouter") {
			t.Fatalf("%v: the reference did not fail to connect:\n%s", args, want)
		}
		if got != want {
			t.Errorf("%v:\n%s\nreference:\n%s", args, got, want)
		}
	}
}

// openrouter-key refuses to read a key that would be shown or comes from a file, before it
// asks anything. This runs on every system, so what the pipe holds is no valid key: a broken
// program that read it could still not save it over the user's own.
func TestKeyWithoutATerminalIsRefused(t *testing.T) {
	for _, program := range []string{program(t, referenceEnv), program(t, candidateEnv)} {
		for name, stdin := range map[string]io.Reader{"nothing": nil, "a pipe": strings.NewReader("sk made up\n")} {
			root := emptyWorkspace(t)
			var stdout, stderr bytes.Buffer
			cmd := exec.Command(program, "openrouter-key")
			cmd.Dir, cmd.Env, cmd.Stdin, cmd.Stdout, cmd.Stderr, cmd.WaitDelay = root, shutOut(root, root), stdin, &stdout, &stderr, time.Second
			err := cmd.Run()
			got := fmt.Sprintf("%v: %s%s", err, stdout.String(), stderr.String())
			if got != "exit status 2: Run orchestra openrouter-key in an interactive terminal; the key is entered hidden.\n" {
				t.Errorf("%s, stdin is %s: %q", program, name, got)
			}
		}
	}
}
