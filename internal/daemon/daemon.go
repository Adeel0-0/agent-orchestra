// Package daemon is the conductor (orchestra/daemon.py): it reads handoff events
// from a persisted cursor and runs verify, commit and push once per handoff that
// the policy approves. A dirty tree on its own never triggers anything.
package daemon

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/bus"
	"github.com/Adeel0-0/agent-orchestra/internal/config"
	"github.com/Adeel0-0/agent-orchestra/internal/gitsync"
	"github.com/Adeel0-0/agent-orchestra/internal/model"
	"github.com/Adeel0-0/agent-orchestra/internal/policy"
	"github.com/Adeel0-0/agent-orchestra/internal/runner"
	"github.com/Adeel0-0/agent-orchestra/internal/watcher"
)

const orchestraAgent = "orchestra"

// ErrDaemonRunning means another daemon holds .orchestra/daemon.lock.
var ErrDaemonRunning = errors.New("Another Orchestra daemon is already running in this workspace.")

// Daemon holds one workspace's state machine.
type Daemon struct {
	Config config.Config
	Root   string
	Dir    string
	Bus    *bus.EventBus
	Locks  *bus.LockManager
	Runner *runner.Runner
	Git    *gitsync.Engine
	State  model.State
	// ShouldShip is the shipping policy; tests may wrap it to observe its inputs.
	ShouldShip func(model.HandoffPayload, map[string]any) bool

	cursorFile string
	cursor     int64
	// route is where the configured remote was when Start began; nil if not looked at.
	route *gitsync.Route
	// ctx is Start's: once it is cancelled, running commands are stopped and nothing more is
	// verified, committed or published.
	ctx context.Context
}

// NewGit is the git engine for cfg's workspace. The runtime folder is left out of
// staging and of handoff snapshots when it lies inside the workspace: the daemon
// writes its events and lock there after every release.
func NewGit(cfg config.Config) *gitsync.Engine {
	g := gitsync.New(cfg.WorkspaceRoot)
	runtime := filepath.Join(g.Root, cfg.OrchestraDir) // as New places it
	rel, err := filepath.Rel(g.Root, runtime)
	if err == nil && rel != "." && rel != ".." && !strings.HasPrefix(rel, ".."+string(filepath.Separator)) {
		g.Exclude = filepath.ToSlash(rel)
	}
	return g
}

// New opens the workspace from cfg and loads the event cursor.
func New(cfg config.Config) (*Daemon, error) {
	root, err := filepath.Abs(cfg.WorkspaceRoot)
	if err != nil {
		return nil, err
	}
	dir := filepath.Join(root, cfg.OrchestraDir)
	b, err := bus.NewEventBus(dir)
	if err != nil {
		return nil, err
	}
	locks, err := bus.NewLockManager(dir)
	if err != nil {
		return nil, err
	}
	d := &Daemon{
		Config: cfg, Root: root, Dir: dir, Bus: b, Locks: locks,
		Runner: runner.New(root), Git: NewGit(cfg),
		State: model.IdleClean, ShouldShip: policy.ShouldShip,
		cursorFile: filepath.Join(dir, "daemon_cursor.json"),
		ctx:        context.Background(),
	}
	d.cursor = d.loadCursor()
	return d, nil
}

// loadCursor resumes where the last daemon stopped. A first run starts at the
// end of the log, so old handoffs are never replayed.
// A cursor that is not a regular file, is larger than maxCursorBytes, or does
// not hold a usable offset counts as missing.
func (d *Daemon) loadCursor() int64 {
	data, ok := readCursorFile(d.cursorFile)
	if ok {
		var c struct {
			Offset *float64 `json:"offset"`
		}
		if json.Unmarshal(data, &c) == nil && c.Offset != nil {
			if off, ok := cursorOffset(*c.Offset, d.Bus.EndOffset()); ok {
				return off
			}
		}
	}
	return d.Bus.EndOffset()
}

// maxCursorBytes caps the cursor read; the daemon writes about 20 bytes.
const maxCursorBytes = 64 << 10

// readCursorFile reads path only if it is a regular file (not a link, folder or
// device) of at most maxCursorBytes.
func readCursorFile(path string) ([]byte, bool) {
	info, err := os.Lstat(path)
	if err != nil || !info.Mode().IsRegular() {
		return nil, false
	}
	f, err := os.Open(path)
	if err != nil {
		return nil, false
	}
	defer f.Close()
	data, err := io.ReadAll(io.LimitReader(f, maxCursorBytes+1))
	if err != nil || len(data) > maxCursorBytes {
		return nil, false
	}
	return data, true
}

// cursorOffset turns a saved offset into a byte offset, truncating a fraction as
// before. A negative offset, or one past the end of the log, is not usable: the
// first fails every read (or tries to allocate the whole gap), and the second
// makes ReadFrom restart at 0 and replay every old handoff. The float is checked
// before the conversion, whose result is undefined out of range.
func cursorOffset(f float64, end int64) (int64, bool) {
	if !(f > -1<<63 && f < 1<<63) {
		return 0, false
	}
	off := int64(f)
	if off < 0 || off > end {
		return 0, false
	}
	return off, true
}

// SaveCursor writes daemon_cursor.json through a temp file. Windows sharing
// refusals are retried briefly; any other failure is returned (and stops Start).
func (d *Daemon) SaveCursor() error {
	tmp := strings.TrimSuffix(d.cursorFile, ".json") + ".tmp"
	if err := writeNewFile(tmp, []byte(fmt.Sprintf(`{"offset": %d}`, d.cursor))); err != nil {
		return err
	}
	return bus.RetrySharing(func() error { return os.Rename(tmp, d.cursorFile) })
}

// writeNewFile writes data to a file created fresh at path. Whatever is at path
// is removed first (a planted symlink, junction or hard link goes, not its
// target), and the exclusive create refuses anything planted again in between
// instead of following it.
func writeNewFile(path string, data []byte) error {
	err := bus.RetrySharing(func() error { return os.Remove(path) })
	if err != nil && !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	f, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o644)
	if err != nil {
		return err
	}
	_, writeErr := f.Write(data)
	closeErr := f.Close()
	if writeErr != nil {
		return writeErr
	}
	return closeErr
}

// GitInfo is the "git" block of the status report.
type GitInfo struct {
	Branch       string `json:"branch"`
	HeadSHA      string `json:"head_sha"`
	IsClean      bool   `json:"is_clean"`
	ChangedCount int    `json:"changed_count"`
}

// Status is the status report, with Python's key order.
type Status struct {
	State       model.State       `json:"state"`
	IsLocked    bool              `json:"is_locked"`
	ActiveLock  map[string]any    `json:"active_lock"`
	Git         *GitInfo          `json:"git"`
	LatestEvent *model.AgentEvent `json:"latest_event"`
}

// GetStatus reports the current state.
func (d *Daemon) GetStatus() Status {
	st := Status{State: d.State, IsLocked: d.Locks.IsLocked(), ActiveLock: d.Locks.CurrentLock(), LatestEvent: d.Bus.Latest()}
	if d.Git.IsGitRepo() {
		g := d.Git.Status()
		st.Git = &GitInfo{Branch: g.Branch, HeadSHA: g.HeadSHA, IsClean: g.IsClean, ChangedCount: len(g.ChangedFiles)}
	}
	return st
}

// Tick consumes new events (a handoff may run the pipeline), then refreshes the state.
func (d *Daemon) Tick() (Status, error) {
	// A log that shrank (truncated or rotated) would make ReadFrom restart at 0
	// and replay every old handoff; resume at its new end instead.
	if end := d.Bus.EndOffset(); d.cursor > end {
		d.cursor = end
		if err := d.SaveCursor(); err != nil {
			return Status{}, err
		}
	}
	events, next, err := d.Bus.ReadFrom(d.cursor)
	if err != nil {
		return Status{}, err
	}
	if next != d.cursor {
		// Advance before handling, so a crash mid-pipeline never re-ships the same handoff.
		d.cursor = next
		if err := d.SaveCursor(); err != nil {
			return Status{}, err
		}
	}
	for _, evt := range events {
		if err := d.handleEvent(evt); err != nil {
			return Status{}, err
		}
	}

	switch {
	case d.Locks.IsLocked():
		d.State = model.WriterActive
	case d.State == model.Error || d.State == model.PausedCheckpoint:
		// Held until the next writer claims.
	default:
		// A dirty tree is only reported. Nothing ships without a handoff event.
		dirty := false
		if d.Git.IsGitRepo() {
			dirty = !d.Git.Status().IsClean
		}
		if dirty {
			d.State = model.ReadyNeedsVerify
		} else {
			d.State = model.IdleClean
		}
	}
	return d.GetStatus(), nil
}

func (d *Daemon) handleEvent(evt model.AgentEvent) error {
	if evt.EventType != model.HandoffRequest {
		return nil
	}
	data := make(map[string]any, len(evt.Payload)+2)
	for k, v := range evt.Payload {
		data[k] = v
	}
	data["agent_id"] = evt.SourceAgent
	data["timestamp"] = evt.Timestamp
	handoff := model.HandoffFromDict(data)
	released, _ := evt.Payload["released_lock"].(map[string]any)

	if !d.ShouldShip(handoff, released) {
		if handoff.Status == "paused" {
			d.State = model.PausedCheckpoint
		}
		return d.emitSkipped(handoff, "policy")
	}

	// Hold the writer lock so no agent starts editing while we verify and commit.
	if d.stopping() {
		return d.emitSkipped(handoff, "daemon_stopped")
	}
	ok, err := d.Locks.Acquire(handoff.TaskID, orchestraAgent, "handoff pipeline", d.Config.LockLeaseSeconds, false)
	if err != nil {
		return err
	}
	if !ok {
		return d.emitSkipped(handoff, "writer_active")
	}
	defer d.Locks.Release(orchestraAgent, false)
	// Ship only the work this handoff handed off (S01): the tree the agent released
	// must still be the tree that would be committed, at the same HEAD. A later
	// writer's work, an edit made without a claim, or a commit made since all change it.
	if d.Git.IsGitRepo() {
		want, known := snapshotOf(evt.Payload)
		if !known {
			return d.emitSkipped(handoff, "tree_unknown")
		}
		got, ok := d.Git.Snapshot()
		if !ok {
			return d.emitSkipped(handoff, "tree_unreadable")
		}
		if got != want {
			return d.emitSkipped(handoff, "tree_changed")
		}
		d.RunPipeline(&want)
		return nil
	}
	d.RunPipeline(nil)
	return nil
}

// snapshotOf reads the "snapshot" a release recorded: {"head": ..., "tree": ...}.
func snapshotOf(payload map[string]any) (gitsync.Snapshot, bool) {
	m, _ := payload["snapshot"].(map[string]any)
	head, headOK := m["head"].(string)
	tree, _ := m["tree"].(string)
	return gitsync.Snapshot{Head: head, Tree: tree}, headOK && tree != ""
}

func (d *Daemon) emitSkipped(h model.HandoffPayload, reason string) error {
	_, err := d.Bus.Emit(string(model.CustomEvent), orchestraAgent, map[string]any{
		"action": "handoff_skipped", "reason": reason, "task_id": h.TaskID, "status": h.Status,
	})
	return err
}

func (d *Daemon) emit(t model.EventType, payload map[string]any) {
	d.Bus.Emit(string(t), orchestraAgent, payload)
}

// RunPipeline verifies, commits, syncs and runs the post-sync hook. A failure
// sets ERROR and runs on_error_command once; nothing re-runs on later ticks.
// handedOff is the work the handoff recorded: only that tree, at that HEAD, is
// committed and pushed (nil outside a Git workspace).
func (d *Daemon) RunPipeline(handedOff *gitsync.Snapshot) bool {
	verify := config.Str(d.Config.Pipeline.VerifyCommand)
	if verify == "" {
		return true
	}
	d.State = model.Verifying
	d.emit(model.VerificationStarted, map[string]any{"command": verify})
	res := d.Runner.Run(runner.ShellCommand(verify), runner.Options{Ctx: d.ctx})
	d.emit(model.VerificationResult, res.Payload())
	if !res.Success {
		d.failPipeline()
		return false
	}

	d.State = model.Syncing
	if d.Config.Git.Enabled && d.Git.IsGitRepo() {
		if !d.executeGitSync(handedOff) {
			d.failPipeline()
			return false
		}
	}
	if post := config.Str(d.Config.Pipeline.PostSyncCommand); post != "" && !d.stopping() {
		d.Runner.Run(runner.ShellCommand(post), runner.Options{Ctx: d.ctx})
	}
	d.State = model.IdleClean
	return true
}

// treeChanged says what differs between the tree found and the one handed off: the
// first paths that changed, and whether HEAD moved.
func (d *Daemon) treeChanged(what string, got, want gitsync.Snapshot) string {
	const shown = 20
	var parts []string
	if got.Head != want.Head {
		parts = append(parts, "HEAD moved")
	}
	if got.Tree != want.Tree {
		names := d.Git.ChangedBetween(want.Tree, got.Tree)
		if len(names) > shown {
			names = append(names[:shown:shown], fmt.Sprintf("and %d more", len(names)-shown))
		}
		if len(names) > 0 {
			parts = append(parts, strings.Join(names, ", "))
		}
	}
	if len(parts) == 0 {
		return what
	}
	return what + ": " + strings.Join(parts, "; ")
}

func (d *Daemon) failPipeline() {
	d.State = model.Error
	if cmd := config.Str(d.Config.Pipeline.OnErrorCommand); cmd != "" && !d.stopping() {
		d.Runner.Run(runner.ShellCommand(cmd), runner.Options{Ctx: d.ctx})
	}
}

func (d *Daemon) syncFailed(step, errText string) bool {
	d.emit(model.GitSyncFailed, map[string]any{"step": step, "error": gitsync.HideCredentials(errText)})
	return false
}

// stopping reports whether the daemon was told to stop.
func (d *Daemon) stopping() bool { return d.ctx.Err() != nil }

// syncStopped reports that the daemon was told to stop before the step that what names.
func (d *Daemon) syncStopped(what string) bool {
	return d.syncFailed("stopped", "the daemon was stopped before "+what)
}

// lookAtRemote remembers where the configured remote is, to notice a change later.
func (d *Daemon) lookAtRemote() {
	route, _ := d.Git.Route(d.Config.Git.Remote) // empty if there is no such remote
	d.route = &route
}

// routeChange says how the way to the remote differs from when the daemon started, "" if
// it does not. The route it returns is the one it looked at: a push or fetch with it goes
// nowhere else, even if the settings change in between. Any agent can change it, even from an isolated session, because worktrees
// share the project's Git settings; restarting the daemon accepts the change.
func (d *Daemon) routeChange() (gitsync.Route, string) {
	if d.route == nil {
		return gitsync.Route{}, ""
	}
	name := d.Config.Git.Remote
	now, err := d.Git.Route(name)
	if missing := errors.Is(err, gitsync.ErrNoRemote); missing && d.route.Push == "" {
		return now, "" // there still is no remote, and fetching will say so
	} else if err != nil && !missing {
		return now, fmt.Sprintf("could not read where remote '%s' points: %v", name, err)
	}
	change := now.Changes(*d.route)
	if change == "" {
		return now, ""
	}
	return now, fmt.Sprintf("since the daemon started, remote '%s' has changed: it now %s; check it, then restart the daemon to accept it", name, change)
}

// pushFailed reports a failed push at step, or at "remote" if git refused it because the way
// to the remote had changed.
func (d *Daemon) pushFailed(step string) bool {
	errText := d.Git.LastError
	if _, msg := d.routeChange(); msg != "" {
		return d.syncFailed("remote", msg)
	}
	return d.syncFailed(step, errText)
}

// executeGitSync stops at the first failing step and emits GIT_SYNC_FAILED naming it.
func (d *Daemon) executeGitSync(want *gitsync.Snapshot) bool {
	cfg := d.Config.Git
	// The pushing steps would refuse a misread name, but only after the commit; check
	// them all before anything is staged.
	if cfg.AutoPush {
		names := [][2]string{{"remote", cfg.Remote}, {"branch", cfg.MainBranch}}
		for _, b := range cfg.SyncBranches {
			names = append(names, [2]string{"branch", b})
		}
		for _, n := range names {
			if msg := gitsync.NameError(n[0], n[1]); msg != "" {
				return d.syncFailed("config", msg)
			}
		}
	}
	if d.stopping() {
		return d.syncStopped("the commit")
	}
	st := d.Git.Status()
	if st.Branch != cfg.MainBranch {
		return d.syncFailed("branch", fmt.Sprintf("checked out '%s', expected '%s'", st.Branch, cfg.MainBranch))
	}
	var route gitsync.Route
	if cfg.AutoPush {
		var msg string
		if route, msg = d.routeChange(); msg != "" {
			return d.syncFailed("remote", msg)
		}
	}

	// Verification ran without the agents' lock, and must not change what would be
	// committed: the tree must still be the one handed off.
	if want != nil {
		got, ok := d.Git.Snapshot()
		if !ok {
			return d.syncFailed("tree", "could not read the work tree: "+d.Git.LastError)
		}
		if got != *want {
			return d.syncFailed("tree", d.treeChanged("the work tree changed after the handoff", got, *want))
		}
	}

	// The one commit to publish: the handed-off HEAD, or the daemon's commit on top of it.
	var work string
	if want != nil {
		work = want.Head
	} else {
		work = d.Git.Head()
	}
	if !st.IsClean && cfg.AutoCommit {
		msg := cfg.CommitPrefix + " automated multi-agent handoff sync\n\nVerified by Agent Orchestra pipeline."
		if !d.Git.StageAll() {
			return d.syncFailed("stage", d.Git.LastError)
		}
		staged := d.Git.StagedTree()
		if want != nil && staged != want.Tree {
			return d.syncFailed("tree", d.treeChanged("the work tree changed after the handoff",
				gitsync.Snapshot{Head: want.Head, Tree: staged}, *want))
		}
		// Someone else's commit of the same files is not this handoff's: with it, "nothing to
		// commit" would leave the work out of the push.
		if want != nil && d.Git.Head() != want.Head {
			return d.syncFailed("tree", "HEAD moved after the handoff; nothing was published")
		}
		// Only the runtime folder changed: nothing to commit.
		if want == nil || staged != d.Git.TreeOf(want.Head) {
			if d.stopping() {
				return d.syncStopped("the commit")
			}
			if !d.Git.Commit(msg) {
				return d.syncFailed("commit", d.Git.LastError)
			}
			work = d.Git.Head()
			// A commit hook may stage more: the commit must hold exactly the handed-off tree.
			if committed := d.Git.TreeOf(work); want != nil && committed != want.Tree {
				reason := d.treeChanged("the commit changed what was handed off",
					gitsync.Snapshot{Head: want.Head, Tree: committed}, *want)
				if !d.Git.UndoCommit(work, want.Head) {
					reason += "; undoing the commit failed: " + d.Git.LastError
				}
				return d.syncFailed("tree", reason)
			}
			// The same files on another parent: someone else committed at the same time.
			if want != nil && !d.Git.IsOnTopOf(work, want.Head) {
				return d.syncFailed("tree", "HEAD moved while the daemon committed; nothing was published")
			}
			d.emit(model.GitCommitted, map[string]any{"commit_message": msg})
		}
	}

	// Everything below publishes the commit, so it only runs when pushing.
	if cfg.AutoPush {
		if d.stopping() {
			return d.syncStopped("the push")
		}
		if !d.Git.Fetch(route.FetchFrom(cfg.Remote)) {
			return d.syncFailed("fetch", d.Git.LastError)
		}
		// Someone who changed the address may have fetched from it too: don't put main on
		// top of that. The commit is read first, so a change after this look comes too late.
		upstream := d.Git.CommitOf(cfg.Remote + "/" + cfg.MainBranch)
		route, msg := d.routeChange()
		if msg == "" && d.route != nil && route.Push == "" {
			// There was no remote to look at, and yet the fetch found one.
			msg = fmt.Sprintf("remote '%s' came and went during the sync", cfg.Remote)
		}
		if msg != "" {
			return d.syncFailed("remote", msg)
		}
		if upstream == "" {
			return d.syncFailed("rebase", fmt.Sprintf("invalid upstream '%s/%s'", cfg.Remote, cfg.MainBranch))
		}
		work, ok := d.Git.RebaseCommit(work, cfg.MainBranch, upstream)
		if !ok {
			return d.syncFailed("rebase", d.Git.LastError)
		}
		// The steps above took time: look again before anything leaves this computer.
		if route, msg = d.routeChange(); msg != "" {
			return d.syncFailed("remote", msg)
		}
		if d.stopping() {
			return d.syncStopped("the push")
		}
		// By its id, not as the branch, which someone else may have moved.
		if !d.Git.FastForwardBranch(cfg.MainBranch, work, cfg.Remote, route) {
			return d.pushFailed("push")
		}
		for _, branch := range cfg.SyncBranches {
			if d.stopping() {
				return d.syncStopped("the push to " + branch)
			}
			if route, msg = d.routeChange(); msg != "" {
				return d.syncFailed("remote", msg)
			}
			if !d.Git.FastForwardBranch(branch, work, cfg.Remote, route) {
				return d.pushFailed("sync:" + branch)
			}
		}
	}

	synced := []string{}
	if cfg.AutoPush {
		synced = append(synced, cfg.SyncBranches...)
	}
	d.emit(model.GitSynced, map[string]any{"main_branch": cfg.MainBranch, "synced_branches": synced, "pushed": cfg.AutoPush})
	return true
}

// OnFilesystemChange emits TASK_PROGRESS and checks the coordination file.
func (d *Daemon) OnFilesystemChange(paths []string) {
	rel := []string{}
	for _, p := range paths {
		r, err := filepath.Rel(d.Root, p)
		if err != nil || r == ".." || strings.HasPrefix(r, ".."+string(filepath.Separator)) {
			continue
		}
		rel = append(rel, r)
	}
	lock := d.Locks.CurrentLock()
	source := "untracked"
	var taskID any
	if lock != nil {
		source = model.PyStr(lock, "agent_id", "unknown")
		taskID = lock["task_id"]
	}
	sample := rel
	if len(sample) > 5 {
		sample = sample[:5]
	}
	d.Bus.Emit(string(model.TaskProgress), source, map[string]any{
		"changed_count": len(rel), "sample_files": sample, "task_id": taskID,
	})

	coord := config.Str(d.Config.CoordinationFile)
	if coord == "" {
		return
	}
	want := strings.ReplaceAll(coord, `\`, "/")
	for _, r := range rel {
		if strings.ReplaceAll(r, `\`, "/") == want {
			d.CheckCoordinationFile()
			return
		}
	}
}

// Same pattern as Python (re.MULTILINE); the captured text is trimmed, which drops a trailing \r.
var activeWriterLine = regexp.MustCompile(`(?m)-\s+\*\*Active writer:\*\*\s*(.+)$`)

// CheckCoordinationFile mirrors the writer named in a coordination file
// (for example docs/coordination.md) into the lock.
func (d *Daemon) CheckCoordinationFile() {
	coord := config.Str(d.Config.CoordinationFile)
	if coord == "" {
		return
	}
	data, err := os.ReadFile(filepath.Join(d.Root, coord))
	if err != nil {
		return
	}
	m := activeWriterLine.FindStringSubmatch(string(data))
	if m == nil {
		return
	}
	writer := strings.TrimSpace(m[1])
	if strings.HasPrefix(strings.ToLower(writer), "none") {
		if d.Locks.IsLocked() {
			current := d.Locks.CurrentLock()
			d.Locks.Release("", true)
			source := "agent"
			if current != nil {
				source = model.PyStr(current, "agent_id", "agent")
			}
			d.Bus.Emit(string(model.HandoffRequest), source, map[string]any{
				"note": "Writer released via coordination file",
				// The file says the writer left, not that the work is finished.
				"status":        "unknown",
				"released_lock": lockOrNil(current),
			})
		}
		return
	}
	agent := strings.TrimSpace(strings.SplitN(writer, ",", 2)[0])
	if !d.Locks.IsLocked() {
		d.Locks.Acquire("auto_task", agent, writer, 1800, false)
		d.Bus.Emit(string(model.AgentClaim), agent, map[string]any{"scope": writer})
	}
}

func lockOrNil(lock map[string]any) any {
	if lock == nil {
		return nil
	}
	return lock
}

// Start saves the cursor (so handoffs sent while the daemon is down run on
// restart), starts the watcher, and ticks every interval until ctx is done.
//
// Only one daemon runs per workspace: Start holds an OS lock on
// .orchestra/daemon.lock while it runs, and a second Start fails with
// ErrDaemonRunning before any tick. The OS frees the lock if the process dies.
// Tick on its own does not take it. Once locked, Start reloads the cursor.
func (d *Daemon) Start(ctx context.Context, interval time.Duration) error {
	d.ctx = ctx
	lockFile, err := d.lockDaemon()
	if err != nil {
		return err
	}
	defer lockFile.Close() // closing the file releases the lock; the file stays
	if d.Config.Git.AutoPush {
		d.lookAtRemote()
	}
	// Another daemon may have moved the cursor since New read it.
	d.cursor = d.loadCursor()
	if err := d.SaveCursor(); err != nil {
		return err
	}
	w := watcher.New(d.Root, d.Config.WatchPaths, d.Config.IgnorePatterns,
		time.Duration(d.Config.DebounceMS)*time.Millisecond, d.OnFilesystemChange)
	if err := w.Start(); err != nil {
		return err
	}
	defer w.Stop()
	for {
		if _, err := d.Tick(); err != nil {
			return err
		}
		select {
		case <-ctx.Done():
			return nil
		case <-time.After(interval):
		}
	}
}

// lockDaemon opens .orchestra/daemon.lock and takes its OS lock without waiting.
// tests/parity/lockholder (mode "daemon") copies this open and lock, and the Rust
// port (orchestra_platform::lock::DaemonLock) matches it: change them together.
func (d *Daemon) lockDaemon() (*os.File, error) {
	f, err := os.OpenFile(filepath.Join(d.Dir, "daemon.lock"), os.O_RDWR|os.O_CREATE, 0o644)
	if err != nil {
		return nil, err
	}
	if err := bus.TryLockFile(f); err != nil {
		f.Close()
		if errors.Is(err, bus.ErrFileLocked) {
			return nil, ErrDaemonRunning
		}
		return nil, err
	}
	return f, nil
}

// Claim acquires the writer lock for an agent and emits AGENT_CLAIM (what `orchestra claim` does).
func Claim(locks *bus.LockManager, b *bus.EventBus, taskID, agent, scope string, lease int, force bool) (bool, error) {
	ok, err := locks.Acquire(taskID, agent, scope, lease, force)
	if err != nil || !ok {
		return ok, err
	}
	_, err = b.Emit(string(model.AgentClaim), agent, map[string]any{"task_id": taskID, "scope": scope})
	return true, err
}

// ReleaseResult describes what `orchestra release` did.
type ReleaseResult struct {
	Released     bool
	HoldingAgent string
	TaskID       string
	// NoSnapshot: a complete handoff in a Git workspace whose tree could not be
	// recorded, so the daemon will not publish it.
	NoSnapshot bool
}

// Release releases the writer lock and emits HANDOFF_REQUEST carrying the lock
// as it was just before release ("released_lock", or null). In a Git workspace (g not
// nil) it also records, before the release, the work handed off: "snapshot" with HEAD
// and the tree a commit of everything would record. The daemon ships nothing else.
func Release(locks *bus.LockManager, b *bus.EventBus, agent, status, summary string, force bool, g *gitsync.Engine) (ReleaseResult, error) {
	var snapshot map[string]any
	noSnapshot := false
	// Only a complete handoff can ship, so only it is fingerprinted.
	if status == "complete" && g != nil && g.IsGitRepo() {
		if snap, ok := g.Snapshot(); ok {
			snapshot = map[string]any{"head": snap.Head, "tree": snap.Tree}
		} else {
			noSnapshot = true
		}
	}
	current := locks.CurrentLock()
	res := ReleaseResult{HoldingAgent: agent, TaskID: "unknown"}
	if current != nil {
		res.HoldingAgent = model.PyStr(current, "agent_id", "")
		res.TaskID = model.PyStr(current, "task_id", "")
	}
	ok, err := locks.Release(agent, force)
	if err != nil || !ok {
		return res, err
	}
	res.Released = true
	res.NoSnapshot = noSnapshot
	source := agent
	if source == "" {
		source = "unknown"
	}
	payload := map[string]any{
		"task_id": res.TaskID, "status": status, "summary": summary, "released_lock": lockOrNil(current),
	}
	if snapshot != nil {
		payload["snapshot"] = snapshot
	}
	_, err = b.Emit(string(model.HandoffRequest), source, payload)
	return res, err
}
