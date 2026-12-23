package parity

import (
	"bufio"
	"bytes"
	"fmt"
	"io"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"runtime"
	"strings"
	"testing"
	"time"
)

// These tests run the real `serve` and `ui` commands of both programs. Neither starts an
// agent, reads the keyring or uses the network: that takes a request these tests don't
// send. Every home folder and data folder is temporary.

var (
	launchPort  = regexp.MustCompile(`127\.0\.0\.1:\d+`)
	launchToken = regexp.MustCompile(`Bearer [A-Za-z0-9_-]{43}\b`)
	launchNonce = regexp.MustCompile(`#bootstrap=[A-Za-z0-9_-]{43}\b`)
)

// launchText replaces what must differ between two runs, checking its exact shape.
func launchText(s, root string) string {
	for _, form := range rootForms(root) {
		s = strings.ReplaceAll(s, form, "<root>")
	}
	s = launchPort.ReplaceAllString(s, "127.0.0.1:<port>")
	s = launchToken.ReplaceAllString(s, "Bearer <token>")
	return launchNonce.ReplaceAllString(s, "#bootstrap=<nonce>")
}

// launched is a running server command.
type launched struct {
	cmd    *exec.Cmd
	stdout *bufio.Reader
	stderr bytes.Buffer
	lines  string // the output read so far
}

func launch(t *testing.T, program, root string, env []string, args ...string) *launched {
	t.Helper()
	l := &launched{cmd: exec.Command(program, args...)}
	l.cmd.Dir, l.cmd.Env, l.cmd.Stderr = root, append(environment(root), env...), &l.stderr
	l.cmd.WaitDelay = time.Second
	out, err := l.cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	l.stdout = bufio.NewReader(out)
	if err := l.cmd.Start(); err != nil {
		t.Fatal(err)
	}
	// Ends a server that hangs, so reads below can't wait for ever.
	timer := time.AfterFunc(stepTimeout, func() { l.cmd.Process.Kill() })
	t.Cleanup(func() { timer.Stop(); l.cmd.Process.Kill(); l.cmd.Wait() })
	return l
}

func (l *launched) read(t *testing.T, lines int) string {
	t.Helper()
	for i := 0; i < lines; i++ {
		line, err := l.stdout.ReadString('\n')
		l.lines += line
		if err != nil {
			t.Fatalf("output ended after %q: %v\n%s", l.lines, err, l.stderr.String())
		}
	}
	return l.lines
}

// stop interrupts the server and describes how it ended. Windows can't send Ctrl+C to one
// program; the Rust tests cover Ctrl+Break there.
func (l *launched) stop(t *testing.T) string {
	t.Helper()
	if runtime.GOOS == "windows" {
		l.cmd.Process.Kill()
		l.cmd.Wait()
		return ""
	}
	if err := l.cmd.Process.Signal(os.Interrupt); err != nil {
		t.Fatal(err)
	}
	rest, _ := io.ReadAll(l.stdout)
	l.cmd.Wait()
	return fmt.Sprintf("%s, then %q and %q", l.cmd.ProcessState, rest, l.stderr.String())
}

func status(t *testing.T, method, url, auth, body string) string {
	t.Helper()
	req, err := http.NewRequest(method, url, strings.NewReader(body))
	if err != nil {
		t.Fatal(err)
	}
	if auth != "" {
		req.Header.Set("Authorization", auth)
	}
	if body != "" {
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("Origin", launchOrigin(url))
	}
	res, err := (&http.Client{Timeout: 10 * time.Second}).Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer res.Body.Close()
	return fmt.Sprintf("%s %s %d", method, launchPort.ReplaceAllString(url, "<origin>"), res.StatusCode)
}

func launchOrigin(url string) string { return "http://" + launchPort.FindString(url) }

func TestServeCommandMatches(t *testing.T) {
	ref, cand := program(t, referenceEnv), program(t, candidateEnv)
	// serving runs one server, and other as a second one on the same data folder.
	serving := func(first, other string) string {
		root := emptyWorkspace(t)
		l := launch(t, first, root, nil, "serve", "--data-dir", "data")
		text := l.read(t, 3)
		origin, auth := launchOrigin(text), "Bearer "+strings.TrimPrefix(launchToken.FindString(text), "Bearer ")
		got := []string{text,
			status(t, "GET", origin+"/api/projects", auth, ""),
			status(t, "GET", origin+"/api/projects", "", ""),
			status(t, "GET", origin+"/", "", ""),
			status(t, "GET", origin+"/", auth, ""),
		}
		second := launch(t, other, root, nil, "serve", "--data-dir", "data")
		out, _ := io.ReadAll(second.stdout)
		second.cmd.Wait()
		got = append(got, fmt.Sprintf("second: %s %q %q", second.cmd.ProcessState, out, second.stderr.String()))
		got = append(got, l.stop(t))
		return launchText(strings.Join(got, "\n"), root)
	}
	want := serving(ref, ref)
	for _, part := range []string{"127.0.0.1:<port>", "Bearer <token>", "second: exit status 2", "[FAILED] "} {
		if !strings.Contains(want, part) {
			t.Fatalf("the reference's result has no %q:\n%s", part, want)
		}
	}
	for name, got := range map[string]string{
		"candidate alone": serving(cand, cand), "candidate second": serving(ref, cand), "candidate first": serving(cand, ref),
	} {
		if got != want {
			t.Errorf("%s:\n%s\nreference:\n%s", name, got, want)
		}
	}
}

func TestUICommandMatches(t *testing.T) {
	ref, cand := program(t, referenceEnv), program(t, candidateEnv)
	if runtime.GOOS == "windows" {
		t.Skip("ui would open the real browser")
	}
	opener := "xdg-open"
	if runtime.GOOS == "darwin" {
		opener = "open"
	}
	shows := func(program string, browser bool, args ...string) string {
		root := emptyWorkspace(t)
		tools := filepath.Join(root, "tools")
		if err := os.Mkdir(tools, 0o755); err != nil {
			t.Fatal(err)
		}
		opened := filepath.Join(root, "opened")
		if browser {
			// Written under another name first, so a half-written address is never read.
			script := "#!/bin/sh\nprintf '%s|' \"$#\" \"$@\" > \"$OPENED.tmp\"\n/bin/mv \"$OPENED.tmp\" \"$OPENED\"\n"
			if err := os.WriteFile(filepath.Join(tools, opener), []byte(script), 0o755); err != nil {
				t.Fatal(err)
			}
		}
		l := launch(t, program, root, []string{"PATH=" + tools, "OPENED=" + opened}, args...)
		text, url := "", ""
		if browser {
			text = l.read(t, 1)
			for deadline := time.Now().Add(10 * time.Second); url == "" && time.Now().Before(deadline); time.Sleep(20 * time.Millisecond) {
				data, _ := os.ReadFile(opened)
				url = string(data)
			}
			text += url
		} else {
			text = l.read(t, 2)
			url = text
		}
		origin, nonce := launchOrigin(url), strings.TrimPrefix(launchNonce.FindString(url), "#bootstrap=")
		exchange := func() string {
			return status(t, "POST", origin+"/api/bootstrap", "", `{"nonce":"`+nonce+`"}`)
		}
		got := []string{text, status(t, "GET", origin+"/", "", ""), exchange(), exchange()}
		// Without --data-dir the data goes to .orchestra in the (temporary) home folder.
		_, err := os.Stat(filepath.Join(filepath.Dir(root), "home", ".orchestra", "server.lock"))
		got = append(got, fmt.Sprintf("in the home folder: %v", err == nil), l.stop(t))
		os.RemoveAll(filepath.Join(filepath.Dir(root), "home"))
		return launchText(strings.Join(got, "\n"), root)
	}
	for _, c := range []struct {
		browser bool
		args    []string
	}{
		{true, []string{"ui", "--data-dir", "data"}}, {true, nil}, {true, []string{"--browser"}}, {false, []string{"ui"}},
	} {
		want, got := shows(ref, c.browser, c.args...), shows(cand, c.browser, c.args...)
		if !strings.Contains(want, "/#bootstrap=<nonce>") || !strings.Contains(want, "/api/bootstrap 200") {
			t.Fatalf("%v: the reference opened no working address:\n%s", c.args, want)
		}
		if got != want {
			t.Errorf("%v, browser %v:\n%s\nreference:\n%s", c.args, c.browser, got, want)
		}
	}
}
