package players

import (
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"
)

// fakeAppServer plays `codex app-server` with the message shapes recorded from
// codex-cli 0.166.0. The test script reads what the player sends and answers.
type fakeAppServer struct {
	t      *testing.T
	out    chan string         // server -> player lines
	in     chan map[string]any // player -> server messages
	done   chan struct{}
	once   sync.Once
	killed bool
	stderr string

	killErr error // what Kill reports
}

func newFakeAppServer(t *testing.T) *fakeAppServer {
	return &fakeAppServer{t: t, out: make(chan string, 64), in: make(chan map[string]any, 64), done: make(chan struct{})}
}

func (f *fakeAppServer) WriteLine(data []byte) error {
	var msg map[string]any
	if err := json.Unmarshal(data, &msg); err != nil {
		f.t.Errorf("player wrote invalid JSON: %s", data)
	}
	select {
	case f.in <- msg:
	case <-f.done:
	}
	return nil
}

func (f *fakeAppServer) Lines(fn func(string) bool) error {
	for {
		select {
		case line := <-f.out:
			if !fn(line) {
				return nil
			}
		case <-f.done:
			return nil
		}
	}
}

func (f *fakeAppServer) CloseStdin()    {}
func (f *fakeAppServer) Stderr() string { return f.stderr }
func (f *fakeAppServer) Kill() error {
	f.once.Do(func() { f.killed = true; close(f.done) })
	return f.killErr
}

func (f *fakeAppServer) send(msg map[string]any) {
	data, _ := json.Marshal(msg)
	select {
	case f.out <- string(data):
	case <-f.done:
	}
}

// expect returns the next message from the player and checks its method.
func (f *fakeAppServer) expect(method string) map[string]any {
	f.t.Helper()
	select {
	case msg := <-f.in:
		if msg["method"] != method {
			f.t.Fatalf("player sent %v, want %s", msg, method)
		}
		return msg
	case <-time.After(5 * time.Second):
		f.t.Fatalf("player never sent %s", method)
	}
	return nil
}

func (f *fakeAppServer) next() map[string]any {
	f.t.Helper()
	select {
	case msg := <-f.in:
		return msg
	case <-time.After(5 * time.Second):
		f.t.Fatal("player sent nothing")
	}
	return nil
}

func (f *fakeAppServer) reply(req map[string]any, result map[string]any) {
	f.send(map[string]any{"jsonrpc": "2.0", "id": req["id"], "result": result})
}

func (f *fakeAppServer) notify(method string, params map[string]any) {
	f.send(map[string]any{"jsonrpc": "2.0", "method": method, "params": params})
}

// handshake answers initialize and thread/start (or thread/resume) and returns the
// thread request and the turn/start request.
func (f *fakeAppServer) handshake(threadMethod string) (map[string]any, map[string]any) {
	init := f.expect("initialize")
	f.reply(init, map[string]any{"userAgent": "fake", "platformFamily": "windows"})
	f.expect("initialized")
	thread := f.expect(threadMethod)
	// Like real Codex, report the permissions it applied (here: what was asked).
	params := thread["params"].(map[string]any)
	sandboxType := map[string]string{"read-only": "readOnly", "workspace-write": "workspaceWrite",
		"danger-full-access": "dangerFullAccess"}[params["sandbox"].(string)]
	f.reply(thread, map[string]any{"thread": map[string]any{"id": "thread-1"}, "model": "gpt-test",
		"approvalPolicy": params["approvalPolicy"], "sandbox": map[string]any{"type": sandboxType}})
	turn := f.expect("turn/start")
	f.reply(turn, map[string]any{"turn": map[string]any{"id": "turn-1", "status": "inProgress"}})
	return thread, turn
}

func (f *fakeAppServer) completeTurn(status string, errMsg string) {
	turn := map[string]any{"id": "turn-1", "status": status}
	if errMsg != "" {
		turn["error"] = map[string]any{"message": errMsg}
	}
	f.notify("turn/completed", map[string]any{"threadId": "thread-1", "turn": turn})
}

func newTestCodexApp(t *testing.T, opts Options, server *fakeAppServer) *CodexAppPlayer {
	t.Helper()
	if opts.Cwd == "" {
		opts.Cwd = t.TempDir()
	}
	p, err := NewCodexApp(opts)
	if err != nil {
		t.Fatal(err)
	}
	p.dial = func(string) (rpcConn, error) { return server, nil }
	return p
}

type recorder struct {
	mu     sync.Mutex
	events []Event
	onEv   func(Event)
}

func (r *recorder) emit(e Event) {
	r.mu.Lock()
	r.events = append(r.events, e)
	hook := r.onEv
	r.mu.Unlock()
	if hook != nil {
		hook(e)
	}
}

func (r *recorder) types() []string {
	r.mu.Lock()
	defer r.mu.Unlock()
	var out []string
	for _, e := range r.events {
		out = append(out, e.Type)
	}
	return out
}

func (r *recorder) find(typ string) *Event {
	r.mu.Lock()
	defer r.mu.Unlock()
	for i := range r.events {
		if r.events[i].Type == typ {
			return &r.events[i]
		}
	}
	return nil
}

func TestCodexAppAsksBeforeACommandAndRunsItWhenAllowed(t *testing.T) {
	server := newFakeAppServer(t)
	p := newTestCodexApp(t, Options{}, server)
	rec := &recorder{}
	// Answer from inside emit, as the terminal chat does: must not deadlock.
	rec.onEv = func(e Event) {
		if e.Type == PermissionRequested {
			if err := p.AnswerPermission(e.Str("request_id"), true); err != nil {
				t.Error(err)
			}
		}
	}
	done := make(chan error, 1)
	go func() { done <- p.Send(context.Background(), "run git status", rec.emit) }()

	thread, turn := server.handshake("thread/start")
	params := thread["params"].(map[string]any)
	if params["sandbox"] != "workspace-write" || params["approvalPolicy"] != "untrusted" || params["cwd"] != p.Opts.Cwd {
		t.Fatalf("thread/start params %v", params)
	}
	input := turn["params"].(map[string]any)["input"].([]any)[0].(map[string]any)
	if input["text"] != "run git status" {
		t.Fatalf("turn input %v", input)
	}
	cmd := `"powershell.exe" -Command 'git status --short'`
	server.notify("item/started", map[string]any{"item": map[string]any{"type": "commandExecution", "id": "exec-1", "command": cmd}})
	server.send(map[string]any{"jsonrpc": "2.0", "id": 0, "method": "item/commandExecution/requestApproval",
		"params": map[string]any{"kind": "command", "threadId": "thread-1", "turnId": "turn-1", "itemId": "exec-1",
			"startedAtMs": 1, "command": cmd, "cwd": p.Opts.Cwd}})
	answer := server.next()
	if answer["id"] != float64(0) || answer["result"].(map[string]any)["decision"] != "accept" {
		t.Fatalf("approval answer %v", answer)
	}
	server.notify("item/commandExecution/outputDelta", map[string]any{"itemId": "exec-1", "delta": "?? a.txt\n"})
	server.notify("item/completed", map[string]any{"item": map[string]any{"type": "commandExecution", "id": "exec-1",
		"status": "completed", "exitCode": 0}})
	server.notify("item/agentMessage/delta", map[string]any{"itemId": "m1", "delta": "Status shows a.txt."})
	server.notify("thread/tokenUsage/updated", map[string]any{"tokenUsage": map[string]any{
		"last": map[string]any{"inputTokens": 100, "outputTokens": 7, "cachedInputTokens": 40}}})
	server.completeTurn("completed", "")
	if err := <-done; err != nil {
		t.Fatal(err)
	}

	got := strings.Join(rec.types(), ",")
	want := "session.started,tool.started,permission.requested,tool.output,tool.finished,text.delta,usage,turn.completed"
	if got != want {
		t.Fatalf("events\n got %s\nwant %s", got, want)
	}
	if perm := rec.find(PermissionRequested); perm.Str("tool") != "run_command" || perm.Data["input"].(map[string]any)["command"] != cmd {
		t.Fatalf("permission %v", perm.Data)
	}
	if fin := rec.find(ToolFinished); fin.Data["ok"] != true {
		t.Fatalf("tool finished %v", fin.Data)
	}
	if u := rec.find(Usage); u.Data["input_tokens"] != int64(100) || u.Data["output_tokens"] != int64(7) {
		t.Fatalf("usage %v", u.Data)
	}
	if p.SessionID() != "thread-1" || rec.find(SessionStarted).Data["model"] != "gpt-test" {
		t.Fatal("thread id or model not recorded")
	}
	if !server.killed {
		t.Fatal("app server left running after the turn")
	}
}

func TestCodexAppDeclinedChangeAndFileEvents(t *testing.T) {
	server := newFakeAppServer(t)
	p := newTestCodexApp(t, Options{}, server)
	rec := &recorder{}
	done := make(chan error, 1)
	go func() { done <- p.Send(context.Background(), "edit", rec.emit) }()
	server.handshake("thread/start")
	file := filepath.Join(p.Opts.Cwd, "notes", "x.txt")
	change := map[string]any{"type": "fileChange", "id": "fc-1",
		"changes": []any{map[string]any{"path": file, "kind": map[string]any{"type": "add"}}}}
	server.notify("item/started", map[string]any{"item": change})
	server.send(map[string]any{"jsonrpc": "2.0", "id": 5, "method": "item/fileChange/requestApproval",
		"params": map[string]any{"threadId": "thread-1", "turnId": "turn-1", "itemId": "fc-1", "startedAtMs": 1}})
	var perm *Event
	for i := 0; i < 100 && perm == nil; i++ {
		perm = rec.find(PermissionRequested)
		time.Sleep(10 * time.Millisecond)
	}
	if perm == nil || perm.Str("tool") != "edit_file" || perm.Data["input"].(map[string]any)["paths"].([]string)[0] != "notes/x.txt" {
		t.Fatalf("permission %v", perm)
	}
	if err := p.AnswerPermission(perm.Str("request_id"), false); err != nil {
		t.Fatal(err)
	}
	if answer := server.next(); answer["id"] != float64(5) || answer["result"].(map[string]any)["decision"] != "decline" {
		t.Fatalf("answer %v", answer)
	}
	if err := p.AnswerPermission(perm.Str("request_id"), true); err == nil {
		t.Fatal("answered the same request twice")
	}
	// A later, approved change reports the file.
	change["status"] = "completed"
	server.notify("item/completed", map[string]any{"item": change})
	server.completeTurn("completed", "")
	<-done
	if fc := rec.find(FileChanged); fc == nil || fc.Str("path") != "notes/x.txt" || fc.Str("kind") != "add" {
		t.Fatalf("file changed %v", fc)
	}
}

func TestCodexAppResumesTheThreadInReadOnlyMode(t *testing.T) {
	server := newFakeAppServer(t)
	p := newTestCodexApp(t, Options{SessionID: "thread-1", Permission: "read-only", Model: "gpt-x"}, server)
	rec := &recorder{}
	done := make(chan error, 1)
	go func() { done <- p.Send(context.Background(), "again", rec.emit) }()
	thread, _ := server.handshake("thread/resume")
	params := thread["params"].(map[string]any)
	// read-only never asks: Codex could otherwise ask to leave the read-only sandbox.
	if params["threadId"] != "thread-1" || params["sandbox"] != "read-only" || params["approvalPolicy"] != "never" || params["model"] != "gpt-x" {
		t.Fatalf("resume params %v", params)
	}
	server.completeTurn("completed", "")
	<-done
}

func TestCodexAppRefusesUnsupportedServerRequests(t *testing.T) {
	server := newFakeAppServer(t)
	p := newTestCodexApp(t, Options{Permission: "full"}, server)
	rec := &recorder{}
	done := make(chan error, 1)
	go func() { done <- p.Send(context.Background(), "x", rec.emit) }()
	thread, _ := server.handshake("thread/start")
	if params := thread["params"].(map[string]any); params["approvalPolicy"] != "never" || params["sandbox"] != "danger-full-access" {
		t.Fatalf("full mode params %v", params)
	}
	server.send(map[string]any{"jsonrpc": "2.0", "id": "q1", "method": "item/tool/requestUserInput", "params": map[string]any{}})
	if answer := server.next(); answer["id"] != "q1" || answer["error"] == nil {
		t.Fatalf("answer %v", answer)
	}
	server.completeTurn("completed", "")
	<-done
}

func TestCodexAppFailedTurnAndEarlyExitBecomeErrors(t *testing.T) {
	server := newFakeAppServer(t)
	p := newTestCodexApp(t, Options{}, server)
	rec := &recorder{}
	done := make(chan error, 1)
	go func() { done <- p.Send(context.Background(), "x", rec.emit) }()
	server.handshake("thread/start")
	server.completeTurn("failed", "You've hit your usage limit.")
	<-done
	if e := rec.find(Error); e == nil || !strings.Contains(e.Str("message"), "usage limit") {
		t.Fatalf("error %v", e)
	}
	if tc := rec.find(TurnCompleted); tc.Str("stop_reason") != "error" {
		t.Fatalf("stop %v", tc.Data)
	}

	server2 := newFakeAppServer(t)
	server2.stderr = "boot failed: config.toml is invalid\n"
	p2 := newTestCodexApp(t, Options{}, server2)
	rec2 := &recorder{}
	go func() { done <- p2.Send(context.Background(), "x", rec2.emit) }()
	server2.expect("initialize")
	server2.Kill() // the server dies before answering
	<-done
	if e := rec2.find(Error); e == nil || !strings.Contains(e.Str("message"), "config.toml is invalid") {
		t.Fatalf("early exit error %v", e)
	}
	if strings.Join(rec2.types(), ",") != "error,turn.completed" {
		t.Fatalf("events %v", rec2.types())
	}
}

func TestCodexAppCancelInterruptsTheTurn(t *testing.T) {
	server := newFakeAppServer(t)
	p := newTestCodexApp(t, Options{}, server)
	rec := &recorder{}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- p.Send(ctx, "x", rec.emit) }()
	server.handshake("thread/start")
	// Once this text arrives the player has also read the turn id (sent before it).
	server.notify("item/agentMessage/delta", map[string]any{"itemId": "m1", "delta": "working"})
	for i := 0; i < 200 && rec.find(TextDelta) == nil; i++ {
		time.Sleep(10 * time.Millisecond)
	}
	cancel()
	interrupt := server.expect("turn/interrupt")
	if params := interrupt["params"].(map[string]any); params["threadId"] != "thread-1" || params["turnId"] != "turn-1" {
		t.Fatalf("interrupt %v", params)
	}
	select {
	case err := <-done:
		if err != context.Canceled {
			t.Fatalf("Send returned %v", err)
		}
	case <-time.After(10 * time.Second):
		t.Fatal("Send did not return after cancel")
	}
	if !server.killed {
		t.Fatal("app server not stopped after cancel")
	}
}

func TestCodexAppRefusesToRunWhenCodexIgnoresThePermissions(t *testing.T) {
	server := newFakeAppServer(t)
	p := newTestCodexApp(t, Options{}, server)
	rec := &recorder{}
	done := make(chan error, 1)
	go func() { done <- p.Send(context.Background(), "x", rec.emit) }()
	init := server.expect("initialize")
	server.reply(init, map[string]any{})
	server.expect("initialized")
	thread := server.expect("thread/start")
	// Codex fell back to a config.toml that allows everything.
	server.reply(thread, map[string]any{"thread": map[string]any{"id": "thread-1"},
		"approvalPolicy": "never", "sandbox": map[string]any{"type": "dangerFullAccess"}})
	<-done
	if e := rec.find(Error); e == nil || !strings.Contains(e.Str("message"), "did not apply the requested permissions") {
		t.Fatalf("error %v", e)
	}
	for _, typ := range rec.types() {
		if typ == SessionStarted {
			t.Fatal("turn started despite the wrong permissions")
		}
	}
	select {
	case msg := <-server.in:
		t.Fatalf("player sent %v after refusing", msg)
	default:
	}
}

func TestCodexAppDeclinesWriteAccessOutsideTheProject(t *testing.T) {
	server := newFakeAppServer(t)
	p := newTestCodexApp(t, Options{}, server)
	rec := &recorder{}
	done := make(chan error, 1)
	go func() { done <- p.Send(context.Background(), "x", rec.emit) }()
	server.handshake("thread/start")
	outside := filepath.Dir(p.Opts.Cwd)
	server.send(map[string]any{"jsonrpc": "2.0", "id": 3, "method": "item/fileChange/requestApproval",
		"params": map[string]any{"threadId": "thread-1", "turnId": "turn-1", "itemId": "fc-9", "startedAtMs": 1, "grantRoot": outside}})
	if answer := server.next(); answer["id"] != float64(3) || answer["result"].(map[string]any)["decision"] != "decline" {
		t.Fatalf("answer %v", answer)
	}
	server.completeTurn("completed", "")
	<-done
	if rec.find(PermissionRequested) != nil || rec.find(Notice) == nil {
		t.Fatalf("events %v", rec.types())
	}
}

func TestCodexAppApprovalIdsDifferBetweenTurns(t *testing.T) {
	ids := map[string]bool{}
	p := (*CodexAppPlayer)(nil)
	for turn := 0; turn < 2; turn++ {
		server := newFakeAppServer(t)
		if p == nil {
			p = newTestCodexApp(t, Options{}, server)
		} else {
			p.dial = func(string) (rpcConn, error) { return server, nil }
		}
		rec := &recorder{}
		done := make(chan error, 1)
		go func() { done <- p.Send(context.Background(), "x", rec.emit) }()
		server.handshake(map[bool]string{true: "thread/start", false: "thread/resume"}[turn == 0])
		// Each app-server process numbers its requests from 0 again.
		server.send(map[string]any{"jsonrpc": "2.0", "id": 0, "method": "item/commandExecution/requestApproval",
			"params": map[string]any{"threadId": "thread-1", "turnId": "turn-1", "itemId": "e", "startedAtMs": 1, "command": "ls"}})
		var perm *Event
		for i := 0; i < 200 && perm == nil; i++ {
			perm = rec.find(PermissionRequested)
			time.Sleep(10 * time.Millisecond)
		}
		if perm == nil {
			t.Fatal("no permission request")
		}
		ids[perm.Str("request_id")] = true
		p.AnswerPermission(perm.Str("request_id"), false)
		server.next()
		server.completeTurn("completed", "")
		<-done
	}
	if len(ids) != 2 {
		t.Fatalf("approval ids repeated across turns: %v", ids)
	}
}

// stuckServer stops reading stdin after the handshake: every later write blocks
// until the process is killed, like a full pipe to a server that hangs.
type stuckServer struct {
	*fakeAppServer
	mu    sync.Mutex
	stuck bool
}

func (s *stuckServer) WriteLine(data []byte) error {
	s.mu.Lock()
	stuck := s.stuck
	s.mu.Unlock()
	if stuck {
		<-s.done
		return context.Canceled
	}
	return s.fakeAppServer.WriteLine(data)
}

func TestCodexAppCancelEndsTheTurnEvenIfCodexStopsReading(t *testing.T) {
	server := &stuckServer{fakeAppServer: newFakeAppServer(t)}
	p := newTestCodexApp(t, Options{}, server.fakeAppServer)
	p.dial = func(string) (rpcConn, error) { return server, nil }
	rec := &recorder{}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- p.Send(ctx, "x", rec.emit) }()
	server.handshake("thread/start")
	server.notify("item/agentMessage/delta", map[string]any{"itemId": "m1", "delta": "working"})
	for i := 0; i < 200 && rec.find(TextDelta) == nil; i++ {
		time.Sleep(10 * time.Millisecond)
	}
	server.mu.Lock()
	server.stuck = true
	server.mu.Unlock()
	start := time.Now()
	cancel()
	select {
	case <-done:
		if time.Since(start) > 6*time.Second {
			t.Fatalf("cancel took %v", time.Since(start))
		}
	case <-time.After(10 * time.Second):
		t.Fatal("Send hung after cancel while Codex was not reading")
	}
	if !server.killed {
		t.Fatal("app server not killed")
	}
}
