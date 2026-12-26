package app

import (
	"context"
	"errors"
	"fmt"
	"log"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/bus"
	"github.com/Adeel0-0/agent-orchestra/internal/model"
	"github.com/Adeel0-0/agent-orchestra/internal/players"
	"github.com/Adeel0-0/agent-orchestra/internal/runner"
)

const (
	maxPromptBytes     = 256 * 1024
	writerLeaseSeconds = 120
	blockedLeaseSecond = 86400
	subscriberBuffer   = 128
	defaultHeartbeat   = 30 * time.Second
	settleLimit        = 5 * time.Second
)

// Factory builds the player for a session's next turn in cwd. The server never
// imports the player registry; the caller supplies this.
type Factory func(session Session, cwd string) (players.Player, error)

// leaseLock is the part of bus.LockManager the manager renews and releases.
type leaseLock interface {
	Heartbeat(agentID string, extendSeconds int) (bool, error)
	Release(agentID string, force bool) (bool, error)
}

type lease struct {
	lock  leaseLock
	owner string
	dir   string // the .orchestra folder; set for review holds only
}

type turn struct {
	cancel   context.CancelFunc
	done     chan struct{}
	returned chan struct{} // closed when Send returned, which a stuck one does after done

	announced    chan struct{} // closed before turn.completed is published
	announceOnce sync.Once

	cleanupErr error // why cleanup was not confirmed and saved; read it only after done

	mu    sync.Mutex // orders status writes from Cancel/Answer before the turn's final status
	ended bool
}

func (t *turn) running() bool { return !isClosed(t.done) }

func (t *turn) announceEnd() { t.announceOnce.Do(func() { close(t.announced) }) }

func isClosed(ch <-chan struct{}) bool {
	select {
	case <-ch:
		return true
	default:
		return false
	}
}

// Manager owns agent turns independently of HTTP requests and WebSocket subscribers:
// one turn per session, no concurrent turns in overlapping folders, and the engine
// writer lock claimed, renewed and released around every turn (no handoff event).
type Manager struct {
	store          *Store
	factory        Factory
	launch         string
	heartbeatEvery time.Duration
	sendStopLimit  time.Duration // how long a cancelled Send may take to return
	settleLimit    time.Duration // how long a request waits for a turn whose end was announced

	startMu sync.Mutex // serializes Start and recovery so the overlap check is atomic
	pubMu   sync.Mutex // one publish at a time: journal order == delivery order
	mu      sync.Mutex // guards the maps below; never held while calling out

	closed      bool
	players     map[string]players.Player
	turns       map[string]*turn
	subs        map[string]map[*Subscription]struct{}
	paths       map[string]string
	permissions map[string]map[string]bool
	leases      map[string]lease
	snapRev     map[string]int64
	holds       map[string][]string // folders held by a running review action, by session
	runs        map[string]context.CancelFunc

	jobs          sync.WaitGroup  // background review jobs (Verify)
	closing       context.Context // cancelled by Close, which stops running verifications
	stopVerifying context.CancelFunc
	verifyTimeout time.Duration
	runIdle       time.Duration // a run stops a member turn that shows no events this long
	runVerify     func(folder, command string, opts runner.Options) runner.Result
	runStartMu    sync.Mutex // makes the one-active-run-per-project check atomic
	routesMu      sync.Mutex // guards the record of push addresses (gitsettings.go)
	prCommand     func(cwd string, args ...string) (string, error)
}

// NewManager creates a session manager over store.
func NewManager(store *Store, factory Factory) *Manager {
	closing, stopVerifying := context.WithCancel(context.Background())
	return &Manager{
		closing: closing, stopVerifying: stopVerifying,
		store: store, factory: factory, launch: model.RandomHex(16), heartbeatEvery: defaultHeartbeat,
		sendStopLimit: players.SendStopTimeout, settleLimit: settleLimit,
		players: map[string]players.Player{}, turns: map[string]*turn{},
		subs: map[string]map[*Subscription]struct{}{}, paths: map[string]string{},
		permissions: map[string]map[string]bool{}, leases: map[string]lease{}, snapRev: map[string]int64{},
		holds: map[string][]string{}, runs: map[string]context.CancelFunc{}, runIdle: defaultRunIdle, verifyTimeout: defaultVerifyTime, prCommand: runGH,
		runVerify: func(folder, command string, opts runner.Options) runner.Result {
			return runner.New(folder).Run(runner.ShellCommand(command), opts)
		},
	}
}

func (m *Manager) snapshot(sid string) (map[string]any, int64, bool) {
	m.mu.Lock()
	player := m.players[sid]
	last, seen := m.snapRev[sid]
	m.mu.Unlock()
	sp, ok := player.(players.Snapshotter)
	if !ok {
		return nil, 0, false
	}
	rev := sp.SnapshotRevision()
	if seen && last == rev {
		return nil, 0, false
	}
	return sp.SnapshotState(), rev, true
}

// Publish journals event (with a player snapshot when its revision changed) and
// delivers the record to subscribers. A subscriber whose buffer is full is dropped
// and told to reconnect; it can never stall the turn.
func (m *Manager) Publish(sid string, event map[string]any) (Record, error) {
	m.pubMu.Lock()
	defer m.pubMu.Unlock()
	state, rev, snap := m.snapshot(sid)
	rec, err := m.store.Append(sid, event, state)
	if err != nil {
		return rec, err
	}
	m.mu.Lock()
	if snap && state != nil {
		if _, alive := m.players[sid]; alive {
			m.snapRev[sid] = rev
		}
	}
	var targets []*Subscription
	for sub := range m.subs[sid] {
		targets = append(targets, sub)
	}
	for _, sub := range targets {
		select {
		case sub.ch <- rec:
		default:
			delete(m.subs[sid], sub)
			sub.drop()
		}
	}
	m.mu.Unlock()
	return rec, nil
}

func (m *Manager) publishQuiet(sid string, event map[string]any) {
	if _, err := m.Publish(sid, event); err != nil {
		log.Printf("orchestra app: journal write failed for session %s: %v", sid, err)
	}
}

func (m *Manager) folderOf(session Session) (string, error) {
	if session.Worktree != nil && *session.Worktree != "" {
		return *session.Worktree, nil
	}
	p, err := m.store.Project(session.ProjectID)
	if err != nil {
		return "", err
	}
	return p.Path, nil
}

// Start validates and begins one turn. It returns as soon as the turn is running;
// the turn belongs to the manager, not the caller. prompt is any so JSON values are
// validated here with the Python message.
func (m *Manager) Start(sid string, prompt any) error {
	return m.StartWithImages(sid, prompt, nil)
}

// Busy reports whether a turn is running in the session (a cheap early check; Start
// still decides under its own lock).
func (m *Manager) Busy(sid string) bool {
	m.mu.Lock()
	defer m.mu.Unlock()
	t := m.turns[sid]
	return t != nil && t.running()
}

// settle waits for the session's turn if its end was already announced. The page lets the user
// go on as soon as it sees that event, but the agent's cleanup comes after it: without this, a
// quick click was refused because "a turn is running". After settleLimit the caller refuses as
// before. Hold no lock here: the end of a turn needs them.
func (m *Manager) settle(sid string) {
	m.mu.Lock()
	t := m.turns[sid]
	m.mu.Unlock()
	if t == nil || !isClosed(t.announced) {
		return
	}
	timer := time.NewTimer(m.settleLimit)
	defer timer.Stop()
	select { // the caller looks again
	case <-t.done:
	case <-timer.C:
	}
}

// StartWithImages is Start for a prompt with attached images (already stored by
// Store.SaveAttachments). Agents that cannot look at images refuse the turn.
func (m *Manager) StartWithImages(sid string, prompt any, images []Attachment) error {
	m.settle(sid)
	_, err := m.startTurn(sid, prompt, images)
	return err
}

// startTurn begins the turn without waiting for one that is ending. It returns the number of the
// journaled message: this turn's events come after it.
func (m *Manager) startTurn(sid string, prompt any, images []Attachment) (int64, error) {
	m.startMu.Lock()
	defer m.startMu.Unlock()
	m.mu.Lock()
	closed := m.closed
	m.mu.Unlock()
	if closed {
		return 0, conflictErr("Session manager is shutting down")
	}
	text, ok := prompt.(string)
	if !ok || pyStrip(text) == "" || len(text) > maxPromptBytes {
		return 0, requestErr("prompt must contain 1 to 262144 UTF-8 bytes")
	}
	session, err := m.store.Session(sid)
	if err != nil {
		return 0, err
	}
	if closedStatus(session.Status) {
		return 0, conflictErr("This session was " + session.Status + "; start a new session")
	}
	m.mu.Lock()
	t := m.turns[sid]
	m.mu.Unlock()
	if t != nil && t.running() {
		return 0, conflictErr("A turn is already running in this session")
	}
	folder, err := m.folderOf(session)
	if err != nil {
		return 0, err
	}
	cwd, err := resolveStrict(folder)
	if err != nil {
		return 0, requestErr("Project folder is missing or inaccessible")
	}
	if info, err := os.Stat(cwd); err != nil || !info.IsDir() {
		return 0, requestErr("Project path is no longer a folder")
	}
	if err := m.checkOverlap(cwd); err != nil {
		return 0, err
	}
	lock, err := openRuntimeLock(cwd)
	if err != nil {
		return 0, err
	}
	owner := "session-" + sid + "-" + m.launch
	acquired, err := lock.Acquire(sid, owner, "local app turn", writerLeaseSeconds, false)
	if err != nil {
		return 0, err
	}
	if !acquired {
		return 0, conflictErr("The project writer lock is held by another agent")
	}
	started := false
	defer func() {
		if !started {
			lock.Release(owner, false)
		}
	}()
	player, err := m.playerFor(sid, session, cwd)
	if err != nil {
		return 0, err
	}
	var pics []players.Image
	userEvent := map[string]any{"type": "message.user", "text": text}
	if len(images) > 0 {
		if is, ok := player.(players.ImageSender); !ok || !is.AcceptsImages() {
			return 0, requestErr("This agent cannot look at images. Use Codex, Claude Code or an OpenRouter model with vision.")
		}
		var meta []any
		for _, a := range images {
			pics = append(pics, a.Image)
			meta = append(meta, map[string]any{"name": a.Name, "media_type": a.Image.MediaType})
		}
		userEvent["images"] = meta // names only; the pictures stay in the data folder
	}
	m.rememberRoute(session.ProjectID) // before this turn can change it
	sent, err := m.Publish(sid, userEvent)
	if err != nil {
		return 0, err
	}
	ctx, cancel := context.WithCancel(context.Background())
	t = &turn{cancel: cancel, done: make(chan struct{}), returned: make(chan struct{}), announced: make(chan struct{})}
	ls := lease{lock: lock, owner: owner}
	m.mu.Lock()
	m.paths[sid] = cwd
	m.leases[sid] = ls
	m.turns[sid] = t
	m.mu.Unlock()
	started = true
	go m.run(ctx, sid, text, pics, player, ls, t)
	return sent.Seq, nil
}

func (m *Manager) checkOverlap(cwd string) error {
	blocked, err := m.store.BlockedSessions()
	if err != nil {
		return err
	}
	for _, b := range blocked {
		if m.Busy(b.ID) {
			continue // a running turn, whose folder is in m.paths below
		}
		folder := b.Path
		if b.Worktree != nil && *b.Worktree != "" {
			folder = *b.Worktree
		}
		if overlaps(cwd, resolveLoose(folder)) {
			return conflictErr("Project has an interrupted turn or failed cleanup. Stop leftover processes, then confirm_stopped through the cancel endpoint.")
		}
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	for _, path := range m.paths {
		if overlaps(cwd, path) {
			return conflictErr("Another session is running in this project or an overlapping folder")
		}
	}
	for _, folders := range m.holds {
		for _, path := range folders {
			if overlaps(cwd, path) {
				return conflictErr("A review action (commit, merge, verify...) is running in this folder")
			}
		}
	}
	return nil
}

func (m *Manager) playerFor(sid string, session Session, cwd string) (players.Player, error) {
	m.mu.Lock()
	player := m.players[sid]
	m.mu.Unlock()
	if player != nil {
		return player, nil
	}
	if m.factory == nil {
		return nil, fmt.Errorf("no player factory configured")
	}
	player, err := m.factory(session, cwd)
	if err != nil {
		return nil, err
	}
	if sp, ok := player.(players.Snapshotter); ok {
		state, err := m.store.PlayerState(sid)
		if err != nil {
			return nil, err
		}
		if state != nil {
			if err := sp.RestoreState(state); err != nil {
				return nil, err
			}
		}
	}
	m.mu.Lock()
	m.players[sid] = player
	m.mu.Unlock()
	return player, nil
}

func (m *Manager) heartbeat(ctx context.Context, sid string, ls lease, stop func()) {
	ticker := time.NewTicker(m.heartbeatEvery)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
		}
		if renewLease(ls, writerLeaseSeconds) {
			continue
		}
		func() {
			defer func() { recover() }() // reporting must not prevent stopping the turn
			m.publishQuiet(sid, players.ErrorEvent("Project writer lease was lost; turn stopped.").ToMap())
		}()
		stop()
		return
	}
}

func renewLease(ls lease, seconds int) (renewed bool) {
	defer func() {
		if recover() != nil {
			renewed = false
		}
	}()
	ok, err := ls.lock.Heartbeat(ls.owner, seconds)
	return err == nil && ok
}

// turnOutcome collects what the player emitted during one turn.
type turnOutcome struct {
	mu        sync.Mutex
	finished  bool
	completed bool
	errored   bool
	status    string
	failure   error
}

func (m *Manager) run(ctx context.Context, sid, prompt string, images []players.Image, player players.Player, ls lease, t *turn) {
	defer close(t.done)
	hbCtx, hbStop := context.WithCancel(context.Background())
	hbDone := make(chan struct{})
	go func() {
		defer close(hbDone)
		m.heartbeat(hbCtx, sid, ls, t.cancel)
	}()

	reportGitSettings := m.watchGitSettings(sid) // before the agent can change any
	runCtx, stopRun := context.WithCancel(ctx)
	out := &turnOutcome{status: "idle"}
	emit := func(e players.Event) { m.handleEvent(runCtx, stopRun, sid, e, out, t) }
	sent := make(chan error, 1)
	go func() {
		defer close(t.returned)
		sent <- safeSend(runCtx, player, prompt, images, emit)
	}()
	sendErr := players.AwaitSend(runCtx, sent, m.sendStopLimit)
	if errors.Is(sendErr, players.ErrSendStuck) {
		go func() {
			<-t.returned
			log.Printf("orchestra app: the stuck agent of session %s has returned; its cleanup result: %v", sid, safeCleanup(player))
		}()
	}

	out.mu.Lock()
	out.finished = true
	out.mu.Unlock()
	cancelled := ctx.Err() != nil
	stopRun()
	t.mu.Lock()
	t.ended = true
	t.mu.Unlock()

	status := out.status
	switch {
	case out.failure != nil:
		status = "error"
		m.publishQuiet(sid, players.ErrorEvent("Turn failed: "+out.failure.Error()).ToMap())
	case cancelled:
		status = "cancelled"
	case sendErr != nil:
		status = "error"
		m.publishQuiet(sid, players.ErrorEvent("Turn failed: "+sendErr.Error()).ToMap())
	}

	// An error means the agent's processes may still be running: the session becomes
	// cleanup_failed and its project stays blocked until the user confirms they stopped.
	cleanupErr := sendErr
	if !errors.Is(sendErr, players.ErrSendStuck) { // a stuck Send has no cleanup result yet
		cleanupErr = safeCleanup(player)
	}
	hbStop()
	<-hbDone
	if cleanupErr != nil {
		status = "cleanup_failed"
	}
	if !out.completed {
		if status != "cancelled" && status != "cleanup_failed" {
			status = "error"
		}
		reason := "error"
		if status == "cancelled" {
			reason = "cancelled"
		}
		t.announceEnd()
		m.publishQuiet(sid, map[string]any{"type": players.TurnCompleted, "stop_reason": reason})
	}
	reportGitSettings()
	if cleanupErr == nil {
		// If this cannot be saved, the project is still recorded as not cleaned up, so
		// it must stay blocked here too.
		if err := m.store.EndTurn(sid, status, true); err != nil {
			cleanupErr = fmt.Errorf("saving the end of the turn: %w", err)
		}
	}
	if cleanupErr != nil {
		t.cleanupErr = cleanupErr
		log.Printf("orchestra app: cleanup failed for session %s: %v", sid, cleanupErr)
		if err := m.store.EndTurn(sid, "cleanup_failed", false); err != nil {
			log.Printf("orchestra app: status update failed for session %s: %v", sid, err)
		}
		m.publishQuiet(sid, players.ErrorEvent("Player cleanup failed; project is blocked until leftover processes are stopped and confirmed.").ToMap())
		m.mu.Lock()
		delete(m.permissions, sid)
		m.mu.Unlock()
		// Keep (and extend) the writer lease so no other agent writes over the leftovers.
		if !renewLease(ls, blockedLeaseSecond) {
			log.Printf("orchestra app: could not extend the writer lease of blocked session %s; only Orchestra itself still blocks its folder", sid)
		}
		return
	}
	m.release(sid)
}

// handleEvent is the turn's emit callback. Events after the turn was cancelled or
// after Send returned are dropped, like events after Python's task cancellation.
func (m *Manager) handleEvent(ctx context.Context, stop func(), sid string, e players.Event, out *turnOutcome, t *turn) {
	out.mu.Lock()
	defer out.mu.Unlock()
	if out.finished || ctx.Err() != nil {
		return
	}
	switch e.Type {
	case players.PermissionRequested:
		if rid, ok := e.Data["request_id"].(string); ok {
			m.mu.Lock()
			if m.permissions[sid] == nil {
				m.permissions[sid] = map[string]bool{}
			}
			m.permissions[sid][rid] = true
			m.mu.Unlock()
		}
		if err := m.store.UpdateSession(sid, map[string]any{"status": "waiting_permission"}); err != nil {
			out.failure = err
			stop()
			return
		}
	case players.Error:
		out.errored = true
	case players.TurnCompleted:
		switch reason := e.Str("stop_reason"); {
		case reason == "error" || out.errored:
			out.status = "error"
		case reason == "cancelled":
			out.status = "cancelled"
		default:
			out.status = "idle"
		}
		t.announceEnd()
	}
	if _, err := m.Publish(sid, e.ToMap()); err != nil {
		out.failure = err
		stop()
		return
	}
	if e.Type == players.TurnCompleted {
		// Only a stored terminal event counts: otherwise the turn's cleanup writes
		// one, so anyone following the journal (run coordinators) always sees an end.
		out.completed = true
	}
}

func safeSend(ctx context.Context, player players.Player, prompt string, images []players.Image, emit func(players.Event)) (err error) {
	defer func() {
		if r := recover(); r != nil {
			err = fmt.Errorf("panic: %v", r)
		}
	}()
	if is, ok := player.(players.ImageSender); ok && len(images) > 0 {
		return is.SendWithImages(ctx, prompt, images, emit)
	}
	return player.Send(ctx, prompt, emit)
}

// safeCleanup asks the player whether everything it started stopped. A panic counts
// as a failure.
func safeCleanup(player players.Player) (err error) {
	defer func() {
		if r := recover(); r != nil {
			err = fmt.Errorf("panic: %v", r)
		}
	}()
	return player.Cleanup()
}

func (m *Manager) release(sid string) {
	m.mu.Lock()
	delete(m.players, sid)
	delete(m.snapRev, sid)
	delete(m.permissions, sid)
	delete(m.paths, sid)
	ls, ok := m.leases[sid]
	delete(m.leases, sid)
	m.mu.Unlock()
	if ok {
		if _, err := ls.lock.Release(ls.owner, false); err != nil {
			log.Printf("orchestra app: writer lock release failed for session %s: %v", sid, err)
		}
	}
}

// Wait blocks until the session's current turn (if any) has fully ended.
func (m *Manager) Wait(sid string) {
	m.mu.Lock()
	t := m.turns[sid]
	m.mu.Unlock()
	if t != nil {
		<-t.done
	}
}

// Cancel stops the running turn and waits for it. With no running turn and a blocked
// session (interrupted, or its cleanup is not confirmed), confirmStopped=true records
// the user's confirmation that leftover processes are stopped and releases only this
// session's stale app writer lease.
func (m *Manager) Cancel(sid string, confirmStopped bool) error {
	if _, err := m.store.Session(sid); err != nil {
		return err
	}
	m.mu.Lock()
	t := m.turns[sid]
	m.mu.Unlock()
	running := t != nil && t.running()
	if !running {
		blocked, err := m.store.Blocked(sid)
		switch {
		case err != nil || !blocked:
			return err
		case m.holding(sid):
			return errReviewActionRunning
		case !confirmStopped:
			return conflictErr("Stop leftover processes, then repeat cancel with confirm_stopped=true")
		}
		return m.confirmStopped(sid)
	}
	t.mu.Lock()
	if !t.ended {
		if err := m.store.UpdateSession(sid, map[string]any{"status": "cancelling"}); err != nil {
			t.mu.Unlock()
			return err
		}
		// Cancelling the context stops the player and kills its process tree.
		t.cancel()
	}
	t.mu.Unlock()
	<-t.done
	return nil
}

var errReviewActionRunning = conflictErr("Verify or another review action is still running in this session. Wait for it to finish.")

// holding reports whether a review action (such as Verify) of sid is running.
func (m *Manager) holding(sid string) bool {
	m.mu.Lock()
	defer m.mu.Unlock()
	return m.holds[sid] != nil
}

// confirmStopped unblocks the session. It checks everything again under startMu:
// another confirmation, and even a new turn, may have come first.
func (m *Manager) confirmStopped(sid string) error {
	m.startMu.Lock()
	defer m.startMu.Unlock()
	m.mu.Lock()
	t := m.turns[sid]
	m.mu.Unlock()
	if t != nil && t.running() {
		return conflictErr("A new turn is already running in this session")
	}
	if t != nil && !isClosed(t.returned) {
		return conflictErr("The agent is still stopping. Wait and try again. If it never stops, restart Orchestra, then confirm.")
	}
	if m.holding(sid) {
		return errReviewActionRunning // its cleanup is still to come
	}
	if blocked, err := m.store.Blocked(sid); err != nil || !blocked {
		return err // not blocked: another confirmation came first
	}
	session, err := m.store.Session(sid)
	if err != nil {
		return err
	}
	folder, err := m.folderOf(session)
	if err != nil {
		return err
	}
	if info, err := os.Stat(folder); err == nil && info.IsDir() {
		lock, err := bus.NewLockManager(filepath.Join(folder, ".orchestra"))
		if err != nil {
			return err
		}
		current := lock.CurrentLock()
		agent, _ := current["agent_id"].(string)
		// A failed turn keeps a session- lease and a failed Verify a review- lease.
		if current != nil && current["task_id"] == any(sid) &&
			(strings.HasPrefix(agent, "session-") || strings.HasPrefix(agent, "review-")) {
			if _, err := lock.Release(agent, false); err != nil {
				return err
			}
		}
	}
	status := "cancelled"
	if closedStatus(session.Status) {
		status = session.Status
	}
	if err := m.store.EndTurn(sid, status, true); err != nil {
		return err // still blocked, so the user can confirm again
	}
	m.release(sid)
	_, err = m.Publish(sid, map[string]any{"type": players.Notice, "message": "User confirmed leftover processes are stopped."})
	return err
}

// Answer resolves a pending permission request of this session's running turn.
func (m *Manager) Answer(sid, rid string, allow bool) error {
	if _, err := m.store.Session(sid); err != nil {
		return err
	}
	m.mu.Lock()
	pending := m.permissions[sid][rid]
	player := m.players[sid]
	t := m.turns[sid]
	if pending && player != nil {
		delete(m.permissions[sid], rid)
	}
	m.mu.Unlock()
	if !pending || player == nil {
		return conflictErr("Permission request is not pending in this session")
	}
	if err := player.AnswerPermission(rid, allow); err != nil {
		m.mu.Lock()
		if m.players[sid] == player && m.permissions[sid] != nil {
			m.permissions[sid][rid] = true
		}
		m.mu.Unlock()
		return err
	}
	if t != nil {
		t.mu.Lock()
		defer t.mu.Unlock()
		if !t.ended {
			if err := m.store.UpdateSession(sid, map[string]any{"status": "running"}); err != nil {
				return err
			}
		}
	}
	_, err := m.Publish(sid, map[string]any{"type": "permission.answered", "request_id": rid, "allow": allow})
	return err
}

// Subscription follows one session's journal: replay after a seq, then live records.
type Subscription struct {
	m       *Manager
	sid     string
	after   int64
	ch      chan Record
	slow    chan struct{}
	once    sync.Once
	pending []Record
	live    bool
}

func (s *Subscription) drop() { s.once.Do(func() { close(s.slow) }) }

// Subscribe starts following sid after seq "after" (0 replays everything).
func (m *Manager) Subscribe(sid string, after int64) (*Subscription, error) {
	latest, err := m.store.LastSeq(sid)
	if err != nil {
		return nil, err
	}
	if after < 0 || after > latest {
		return nil, requestErr("after must be a sequence between zero and the last stored event")
	}
	sub := &Subscription{m: m, sid: sid, after: after, ch: make(chan Record, subscriberBuffer), slow: make(chan struct{})}
	m.mu.Lock()
	if m.closed {
		sub.drop()
	} else {
		if m.subs[sid] == nil {
			m.subs[sid] = map[*Subscription]struct{}{}
		}
		m.subs[sid][sub] = struct{}{}
	}
	m.mu.Unlock()
	return sub, nil
}

// Next returns the next record. It returns ErrSlowSubscriber when the subscriber
// fell behind (or the manager closed); reconnect with the last received seq.
func (s *Subscription) Next(ctx context.Context) (Record, error) {
	for {
		if !s.live {
			if len(s.pending) == 0 {
				page, err := s.m.store.Events(s.sid, s.after, 1000)
				if err != nil {
					return Record{}, err
				}
				if len(page) == 0 {
					s.live = true
					continue
				}
				s.pending = page
			}
			rec := s.pending[0]
			s.pending = s.pending[1:]
			s.after = rec.Seq
			return rec, nil
		}
		select {
		case <-s.slow:
			return Record{}, ErrSlowSubscriber
		default:
		}
		select {
		case <-ctx.Done():
			return Record{}, ctx.Err()
		case <-s.slow:
			return Record{}, ErrSlowSubscriber
		case rec := <-s.ch:
			if rec.Seq > s.after {
				s.after = rec.Seq
				return rec, nil
			}
		}
	}
}

// Close stops delivery to this subscription.
func (s *Subscription) Close() {
	s.m.mu.Lock()
	delete(s.m.subs[s.sid], s)
	s.m.mu.Unlock()
}

// Close refuses new turns, cancels running ones (waiting for their cleanup) and
// disconnects subscribers.
func (m *Manager) Close() {
	m.startMu.Lock()
	m.mu.Lock()
	m.closed = true
	m.stopVerifying()
	for _, cancel := range m.runs {
		cancel() // run coordinators cancel their own turns
	}
	var running []string
	for sid, t := range m.turns {
		if t.running() {
			running = append(running, sid)
		}
	}
	m.mu.Unlock()
	m.startMu.Unlock()
	for _, sid := range running {
		if err := m.Cancel(sid, false); err != nil {
			log.Printf("orchestra app: cancelling session %s at shutdown: %v", sid, err)
		}
	}
	m.mu.Lock()
	for sid, subs := range m.subs {
		for sub := range subs {
			sub.drop()
		}
		delete(m.subs, sid)
	}
	m.mu.Unlock()
}

// resolveLoose is Path(p).resolve() without strict: it never fails.
func resolveLoose(p string) string {
	if r, err := resolveStrict(p); err == nil {
		return r
	}
	if abs, err := filepath.Abs(p); err == nil {
		return abs
	}
	return filepath.Clean(p)
}

// overlaps reports whether either folder contains the other (case-insensitive on Windows).
func overlaps(a, b string) bool { return within(a, b) || within(b, a) }

func within(child, parent string) bool {
	c, p := normcase(filepath.Clean(child)), normcase(filepath.Clean(parent))
	if c == p {
		return true
	}
	sep := normcase(string(filepath.Separator))
	if !strings.HasSuffix(p, sep) {
		p += sep
	}
	return strings.HasPrefix(c, p)
}
