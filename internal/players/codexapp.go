package players

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/runner"
)

// CodexAppPlayer drives Codex through `codex app-server`, its JSON-RPC protocol,
// instead of `codex exec`. The difference that matters: the app server asks before
// each command or file change (item/commandExecution/requestApproval,
// item/fileChange/requestApproval) and waits for an answer, so Orchestra can show a
// real approval prompt. Each turn starts the server, resumes the thread, runs one
// turn and stops the server; the thread id is the resumable session id.
//
// Protocol notes come from `codex app-server generate-json-schema` and an exchange
// recorded with codex-cli 0.166.0 on Windows (not committed: it held machine-specific
// details; codexapp_test.go replays the same message shapes).
type CodexAppPlayer struct {
	Opts Options

	// dial starts the app server; tests replace it with a scripted fake.
	dial func(cwd string) (rpcConn, error)

	mu      sync.Mutex
	conn    rpcConn
	pending map[string]pendingApproval // by Orchestra request id

	cleanup cleanupState
}

type pendingApproval struct {
	rpcID  json.RawMessage
	method string
}

// rpcConn is a newline-delimited JSON-RPC stream to a child process.
type rpcConn interface {
	WriteLine(data []byte) error
	Lines(fn func(line string) bool) error
	CloseStdin()
	Kill() error
	Stderr() string
}

// codexApprovalPolicy maps Orchestra permission modes to the app server's sandbox,
// approval policy, and the sandbox type the server reports back. "untrusted" asks
// before every command that is not known safe. read-only uses "never", as `codex exec`
// did: Codex could otherwise ask to run a command outside the read-only sandbox.
var codexApprovalPolicy = map[string][3]string{
	"read-only": {"read-only", "never", "readOnly"},
	"edit":      {"workspace-write", "untrusted", "workspaceWrite"},
	"full":      {"danger-full-access", "never", "dangerFullAccess"},
}

// NewCodexApp returns a Codex player that uses the app server.
func NewCodexApp(opts Options) (*CodexAppPlayer, error) {
	if opts.Permission == "" {
		opts.Permission = "edit"
	}
	if !ValidPermission(opts.Permission) {
		return nil, fmt.Errorf("permission must be one of %v", PermissionModes)
	}
	if opts.SessionID != "" && !ValidSessionID(opts.SessionID) {
		return nil, fmt.Errorf("refusing to resume: saved session id %q is not a plain id", opts.SessionID)
	}
	abs, err := filepath.Abs(opts.Cwd)
	if err != nil {
		return nil, err
	}
	opts.Cwd = abs
	return &CodexAppPlayer{Opts: opts, dial: dialCodexApp, pending: map[string]pendingApproval{}}, nil
}

func dialCodexApp(cwd string) (rpcConn, error) {
	return runner.StartStream([]string{CodexExecutable, "app-server"}, runner.StreamOptions{Cwd: cwd, Interactive: true})
}

// ID is "codex": this is a different transport for the same agent.
func (p *CodexAppPlayer) ID() string { return CodexID }

// Cleanup reports whether every app server this player started is confirmed stopped.
func (p *CodexAppPlayer) Cleanup() error { return p.cleanup.get() }

// SessionID is the Codex thread to resume next turn.
func (p *CodexAppPlayer) SessionID() string { return p.Opts.SessionID }

// AnswerPermission answers a pending approval. It may be called from any goroutine,
// including from inside emit.
func (p *CodexAppPlayer) AnswerPermission(requestID string, allow bool) error {
	p.mu.Lock()
	req, ok := p.pending[requestID]
	delete(p.pending, requestID)
	conn := p.conn
	p.mu.Unlock()
	if !ok || conn == nil {
		return errors.New("permission request is not pending")
	}
	decision := "decline"
	if allow {
		decision = "accept"
	}
	return writeRPC(conn, map[string]any{"jsonrpc": "2.0", "id": req.rpcID, "result": map[string]any{"decision": decision}})
}

func writeRPC(conn rpcConn, msg map[string]any) error {
	data, err := json.Marshal(msg)
	if err != nil {
		return err
	}
	return conn.WriteLine(data)
}

// codexTurn is the state of one turn while its messages are read.
type codexTurn struct {
	p        *CodexAppPlayer
	conn     rpcConn
	emit     func(Event)
	nextID   int
	waiting  map[int]string // our request id -> method
	idsMu    sync.Mutex     // threadID and turnID are read by the cancel goroutine
	threadID string
	turnID   string
	files    map[string][]string // fileChange item id -> paths
	usage    [3]int64            // input, output, cached input tokens of this turn
	nonce    string              // makes approval ids unique across turns (server ids restart at 0)
	images   []Image             // attached to this turn's input
	done     bool
	failure  string
}

func (t *codexTurn) request(method string, params map[string]any) error {
	t.nextID++
	t.waiting[t.nextID] = method
	return writeRPC(t.conn, map[string]any{"jsonrpc": "2.0", "id": t.nextID, "method": method, "params": params})
}

// Send runs one turn. Cancelling ctx interrupts the turn, then stops the server and
// everything it started.
func (p *CodexAppPlayer) Send(ctx context.Context, prompt string, emit func(Event)) error {
	return p.SendWithImages(ctx, prompt, nil, emit)
}

// AcceptsImages: the app server reads local image files (`localImage` input).
func (p *CodexAppPlayer) AcceptsImages() bool { return true }

// SendWithImages runs one turn whose input is the prompt followed by the images.
func (p *CodexAppPlayer) SendWithImages(ctx context.Context, prompt string, images []Image, emit func(Event)) error {
	conn, err := p.dial(p.Opts.Cwd)
	if err != nil {
		p.cleanup.recordStart(err)
		emit(ErrorEvent("Could not start `codex app-server`: " + err.Error()))
		emit(NewEvent(TurnCompleted, map[string]any{"stop_reason": "error"}))
		return nil
	}
	p.mu.Lock()
	p.conn = conn
	p.mu.Unlock()
	defer func() {
		p.mu.Lock()
		p.conn = nil
		p.pending = map[string]pendingApproval{}
		p.mu.Unlock()
		// Kill first: it breaks the pipe, which unblocks any write stuck on a server
		// that stopped reading stdin (CloseStdin would wait for that write's lock).
		p.cleanup.recordStop(conn.Kill())
		conn.CloseStdin()
	}()

	t := &codexTurn{p: p, conn: conn, emit: emit, waiting: map[int]string{}, files: map[string][]string{},
		nonce: randomNonce(), images: images}
	stop := make(chan struct{})
	defer close(stop)
	go func() {
		select {
		case <-ctx.Done():
			// The kill is scheduled before anything else, so a blocked write can never
			// keep the process alive; the interrupt is only a courtesy to stop cleanly.
			timer := time.AfterFunc(2*time.Second, func() { _ = conn.Kill() }) // recorded by the deferred Kill
			defer timer.Stop()
			t.idsMu.Lock()
			thread, turn := t.threadID, t.turnID
			t.idsMu.Unlock()
			if thread != "" && turn != "" {
				go writeRPC(conn, map[string]any{"jsonrpc": "2.0", "id": 9999, "method": "turn/interrupt",
					"params": map[string]any{"threadId": thread, "turnId": turn}})
			}
			<-stop
		case <-stop:
		}
	}()

	if err := t.request("initialize", map[string]any{"clientInfo": map[string]any{"name": "agent-orchestra", "version": "0.1.0"}}); err != nil {
		t.failure = err.Error()
	}
	if t.failure == "" {
		_ = conn.Lines(func(line string) bool {
			if ctx.Err() != nil {
				return false
			}
			var msg map[string]any
			if json.Unmarshal([]byte(line), &msg) != nil {
				return true // not JSON-RPC
			}
			t.handle(prompt, msg)
			return !t.done && t.failure == ""
		})
	}
	if ctx.Err() != nil {
		return ctx.Err()
	}
	if !t.done {
		msg := t.failure
		if msg == "" {
			msg = "codex app-server ended before the turn finished"
			if tail := lastNonEmptyLine(conn.Stderr()); tail != "" {
				msg += ": " + tail
			}
		}
		emit(ErrorEvent(msg))
		emit(NewEvent(TurnCompleted, map[string]any{"stop_reason": "error"}))
	}
	return nil
}

func lastNonEmptyLine(s string) string {
	lines := strings.Split(strings.TrimSpace(s), "\n")
	return strings.TrimSpace(lines[len(lines)-1])
}

// handle reacts to one message from the app server.
func (t *codexTurn) handle(prompt string, msg map[string]any) {
	method, _ := msg["method"].(string)
	rawID, hasID := msg["id"]
	switch {
	case method != "" && hasID: // a request from the server
		t.serverRequest(method, rawID, asMap(msg["params"]))
	case method != "": // a notification
		t.notification(method, asMap(msg["params"]))
	case hasID: // a response to one of our requests
		t.response(rawID, msg, prompt)
	}
}

func (t *codexTurn) response(rawID any, msg map[string]any, prompt string) {
	id, ok := rawID.(float64)
	if !ok {
		return
	}
	method := t.waiting[int(id)]
	delete(t.waiting, int(id))
	if errObj := asMap(msg["error"]); errObj != nil {
		t.failure = fmt.Sprintf("codex app-server %s failed: %v", method, errObj["message"])
		return
	}
	result := asMap(msg["result"])
	opts := t.p.Opts
	policy := codexApprovalPolicy[permissionOrEdit(opts.Permission)]
	switch method {
	case "initialize":
		writeRPC(t.conn, map[string]any{"jsonrpc": "2.0", "method": "initialized"})
		params := map[string]any{"cwd": opts.Cwd, "sandbox": policy[0], "approvalPolicy": policy[1]}
		if opts.Model != "" {
			params["model"] = opts.Model
		}
		next := "thread/start"
		if opts.SessionID != "" {
			next = "thread/resume"
			params["threadId"] = opts.SessionID
		}
		if err := t.request(next, params); err != nil {
			t.failure = err.Error()
		}
	case "thread/start", "thread/resume":
		// Codex falls back to ~/.codex/config.toml for anything it ignores, so check
		// it really applied the sandbox and approval policy Orchestra asked for.
		gotPolicy, _ := result["approvalPolicy"].(string)
		gotSandbox, _ := asMap(result["sandbox"])["type"].(string)
		if gotPolicy != policy[1] || gotSandbox != policy[2] {
			t.failure = fmt.Sprintf("Codex did not apply the requested permissions (asked for %s/%s, got %q/%q); the turn was not started",
				policy[0], policy[1], gotSandbox, gotPolicy)
			return
		}
		thread := asMap(result["thread"])
		id, _ := thread["id"].(string)
		if id == "" || !ValidSessionID(id) {
			t.failure = "codex app-server returned no usable thread id"
			return
		}
		t.idsMu.Lock()
		t.threadID = id
		t.idsMu.Unlock()
		t.p.Opts.SessionID = t.threadID
		model, _ := result["model"].(string)
		var modelValue any
		if model != "" {
			modelValue = model
		}
		t.emit(NewEvent(SessionStarted, map[string]any{"backend_session_id": t.threadID, "model": modelValue}))
		if err := t.request("turn/start", map[string]any{"threadId": t.threadID,
			"input": t.input(prompt)}); err != nil {
			t.failure = err.Error()
		}
	case "turn/start":
		id, _ := asMap(result["turn"])["id"].(string)
		t.idsMu.Lock()
		t.turnID = id
		t.idsMu.Unlock()
	}
}

// input is the turn's user input: the prompt, then each image as a local file.
func (t *codexTurn) input(prompt string) []any {
	in := []any{map[string]any{"type": "text", "text": prompt}}
	for _, img := range t.images {
		in = append(in, map[string]any{"type": "localImage", "path": img.Path})
	}
	return in
}

func (t *codexTurn) serverRequest(method string, rawID any, params map[string]any) {
	id, _ := json.Marshal(rawID)
	switch method {
	case "item/commandExecution/requestApproval", "item/fileChange/requestApproval":
		// The raw JSON keeps a string id "0" distinct from a numeric 0.
		rid := "codex-" + t.nonce + "-" + strings.ReplaceAll(string(id), `"`, "s")
		reason, _ := params["reason"].(string)
		tool, input := "run_command", map[string]any{"command": params["command"], "cwd": params["cwd"]}
		if network := params["networkApprovalContext"]; network != nil {
			input["network"] = network // the command also asks for network access
		}
		if method == "item/fileChange/requestApproval" {
			item, _ := params["itemId"].(string)
			paths := t.files[item]
			tool, input = "edit_file", map[string]any{"paths": paths}
			if len(paths) == 0 {
				reason = strings.TrimSpace(reason + " (Codex did not say which files.)")
			}
			if root, _ := params["grantRoot"].(string); root != "" {
				// A request to write anywhere under root for the rest of the session.
				if !insideFolder(t.p.Opts.Cwd, root) {
					writeRPC(t.conn, map[string]any{"jsonrpc": "2.0", "id": json.RawMessage(id),
						"result": map[string]any{"decision": "decline"}})
					t.emit(NewEvent(Notice, map[string]any{"message": "Declined Codex's request to write outside the project: " + root}))
					return
				}
				input["grant_root"] = root
			}
		}
		if reason == "" {
			reason = "Codex asks before running this."
		}
		t.p.mu.Lock()
		t.p.pending[rid] = pendingApproval{rpcID: id, method: method}
		t.p.mu.Unlock()
		t.emit(NewEvent(PermissionRequested, map[string]any{"request_id": rid, "tool": tool, "input": input, "reason": reason}))
	default:
		// Requests Orchestra has no UI for (user input forms, MCP elicitation, token
		// refresh): refuse them, so Codex carries on without them.
		writeRPC(t.conn, map[string]any{"jsonrpc": "2.0", "id": json.RawMessage(id),
			"error": map[string]any{"code": -32601, "message": "Agent Orchestra does not support " + method}})
	}
}

func (t *codexTurn) notification(method string, params map[string]any) {
	switch method {
	case "item/agentMessage/delta":
		if d, _ := params["delta"].(string); d != "" {
			t.emit(NewEvent(TextDelta, map[string]any{"text": d}))
		}
	case "item/reasoning/summaryTextDelta", "item/reasoning/textDelta":
		if d, _ := params["delta"].(string); d != "" {
			t.emit(NewEvent(ReasoningDelta, map[string]any{"text": d}))
		}
	case "item/commandExecution/outputDelta":
		if d, _ := params["delta"].(string); d != "" {
			t.emit(NewEvent(ToolOutput, map[string]any{"id": params["itemId"], "chunk": d}))
		}
	case "item/started":
		t.itemStarted(asMap(params["item"]))
	case "item/completed":
		t.itemCompleted(asMap(params["item"]))
	case "thread/tokenUsage/updated":
		last := asMap(asMap(params["tokenUsage"])["last"])
		t.usage[0] += asInt64(last["inputTokens"])
		t.usage[1] += asInt64(last["outputTokens"])
		t.usage[2] += asInt64(last["cachedInputTokens"])
	case "error":
		if e := asMap(params["error"]); e != nil {
			if m, _ := e["message"].(string); m != "" {
				t.emit(ErrorEvent(m))
			}
		}
	case "turn/completed":
		turn := asMap(params["turn"])
		t.emit(NewEvent(Usage, map[string]any{"input_tokens": t.usage[0], "cached_input_tokens": t.usage[2],
			"output_tokens": t.usage[1], "cost_usd": nil})) // covered by the subscription
		stop := "end_turn"
		switch turn["status"] {
		case "interrupted":
			stop = "cancelled"
		case "failed":
			stop = "error"
			msg := "Codex turn failed"
			if m, _ := asMap(turn["error"])["message"].(string); m != "" {
				msg = m
			}
			t.emit(ErrorEvent(msg))
		}
		t.emit(NewEvent(TurnCompleted, map[string]any{"stop_reason": stop}))
		t.done = true
	}
}

func (t *codexTurn) itemStarted(item map[string]any) {
	id, _ := item["id"].(string)
	switch item["type"] {
	case "commandExecution":
		t.emit(NewEvent(ToolStarted, map[string]any{"id": id, "name": "run_command", "input": map[string]any{"command": item["command"]}}))
	case "fileChange":
		paths := t.changePaths(item)
		t.files[id] = paths
		t.emit(NewEvent(ToolStarted, map[string]any{"id": id, "name": "edit_file", "input": map[string]any{"paths": paths}}))
	}
}

func (t *codexTurn) itemCompleted(item map[string]any) {
	id, _ := item["id"].(string)
	status, _ := item["status"].(string)
	switch item["type"] {
	case "commandExecution":
		ok := status == "completed" && asInt64(item["exitCode"]) == 0
		t.emit(NewEvent(ToolFinished, map[string]any{"id": id, "ok": ok}))
	case "fileChange":
		ok := status == "completed"
		if ok {
			for _, c := range asSlice(item["changes"]) {
				change := asMap(c)
				path, _ := change["path"].(string)
				kind := "update"
				if k, _ := asMap(change["kind"])["type"].(string); k == "add" || k == "delete" {
					kind = k
				}
				if path != "" {
					t.emit(NewEvent(FileChanged, map[string]any{"path": relativeTo(t.p.Opts.Cwd, path), "kind": kind}))
				}
			}
		}
		t.emit(NewEvent(ToolFinished, map[string]any{"id": id, "ok": ok}))
	}
}

func (t *codexTurn) changePaths(item map[string]any) []string {
	paths := []string{}
	for _, c := range asSlice(item["changes"]) {
		if path, _ := asMap(c)["path"].(string); path != "" {
			paths = append(paths, relativeTo(t.p.Opts.Cwd, path))
		}
	}
	return paths
}

// insideFolder reports whether path is root or inside it.
func insideFolder(root, path string) bool {
	rel, err := filepath.Rel(root, path)
	return err == nil && !filepath.IsAbs(rel) && rel != ".." && !strings.HasPrefix(rel, ".."+string(filepath.Separator))
}

func randomNonce() string {
	b := make([]byte, 4)
	if _, err := rand.Read(b); err != nil {
		return fmt.Sprintf("%x", time.Now().UnixNano())
	}
	return hex.EncodeToString(b)
}

// relativeTo shows paths inside the project relative to it.
func relativeTo(root, path string) string {
	if rel, err := filepath.Rel(root, path); err == nil && !strings.HasPrefix(rel, "..") && !filepath.IsAbs(rel) {
		return filepath.ToSlash(rel)
	}
	return path
}

func asMap(v any) map[string]any {
	m, _ := v.(map[string]any)
	return m
}

func asSlice(v any) []any {
	s, _ := v.([]any)
	return s
}

func asInt64(v any) int64 {
	switch n := v.(type) {
	case float64:
		return int64(n)
	case json.Number:
		i, _ := n.Int64()
		return i
	}
	return 0
}

// codexAppDisabled lets the owner fall back to `codex exec` (no live approvals) by
// setting ORCHESTRA_CODEX_TRANSPORT=exec, for example if a Codex update changes the
// experimental app-server protocol.
func codexAppDisabled() bool { return os.Getenv("ORCHESTRA_CODEX_TRANSPORT") == "exec" }

// NewCodexPlayer returns the app-server Codex player, or the `codex exec` player when
// ORCHESTRA_CODEX_TRANSPORT=exec.
func NewCodexPlayer(opts Options) (Player, error) {
	if codexAppDisabled() {
		return NewCodex(opts)
	}
	return NewCodexApp(opts)
}
