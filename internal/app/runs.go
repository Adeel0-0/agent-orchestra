package app

import (
	"context"
	"errors"
	"fmt"
	"log"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/Adeel0-0/agent-orchestra/internal/bus"
	"github.com/Adeel0-0/agent-orchestra/internal/model"
	"github.com/Adeel0-0/agent-orchestra/internal/players"
)

// Phase 6: runs coordinate several sessions of one project.
//
//   - race: the same prompt goes to 2-4 agents, each in its own isolated session.
//     When all finish, each is verified; the user keeps one (merge) and the rest are
//     discarded.
//   - relay: an implementer works in an isolated session; a reviewer reads the diff
//     in a read-only session on the same worktree and answers with a verdict;
//     requested changes go back to the implementer until the reviewer approves or the
//     round limit is reached; then the result is verified.
//
// Any agent slot may name fallbacks: a turn that ends because of a quota or rate limit
// is retried with the next fallback in a new session on the same worktree.

const (
	maxEntrants      = 4
	maxRounds        = 5
	defaultRounds    = 3
	maxFallbacks     = 3
	reviewDiffBytes  = 60 * 1024
	reviewTaskBytes  = 32 * 1024
	reviewFileNames  = 200
	reviewTextBytes  = 16 * 1024
	reviewStoreBytes = 4 * 1024
	maxReconnects    = 20
	defaultRunIdle   = 30 * time.Minute // a turn with no events this long is stopped
)

// RunRequest is a validated request to start a race or a relay.
type RunRequest struct {
	Kind        string
	Prompt      string
	Entrants    []PlayerSpec // race
	Implementer PlayerSpec   // relay
	Reviewer    PlayerSpec   // relay
	MaxRounds   int          // relay
}

// ParseRunRequest validates the JSON body of POST /api/projects/{pid}/runs.
func ParseRunRequest(data map[string]any) (RunRequest, error) {
	var req RunRequest
	kind, _ := data["kind"].(string)
	prompt, _ := data["prompt"].(string)
	if pyStrip(prompt) == "" || len(prompt) > maxPromptBytes {
		return req, requestErr("prompt must contain 1 to 262144 UTF-8 bytes")
	}
	req.Kind, req.Prompt = kind, prompt
	switch kind {
	case "race":
		list, ok := data["entrants"].([]any)
		if !ok || len(list) < 2 || len(list) > maxEntrants {
			return req, requestErr("A race needs 2 to 4 entrants")
		}
		for _, item := range list {
			spec, err := parseSpec(item, 0)
			if err != nil {
				return req, err
			}
			req.Entrants = append(req.Entrants, spec)
		}
	case "relay":
		var err error
		if req.Implementer, err = parseSpec(data["implementer"], 0); err != nil {
			return req, err
		}
		if req.Reviewer, err = parseSpec(data["reviewer"], 0); err != nil {
			return req, err
		}
		req.MaxRounds = defaultRounds
		if v, ok := data["max_rounds"]; ok && v != nil {
			n, ok := v.(float64)
			if !ok || n != float64(int(n)) || n < 1 || n > maxRounds {
				return req, requestErr("max_rounds must be a whole number from 1 to 5")
			}
			req.MaxRounds = int(n)
		}
	default:
		return req, requestErr("kind must be race or relay")
	}
	return req, nil
}

func parseSpec(v any, depth int) (PlayerSpec, error) {
	obj, ok := v.(map[string]any)
	if !ok {
		return PlayerSpec{}, requestErr("Each agent must be an object with a player")
	}
	for k := range obj {
		if k != "player" && k != "model" && k != "fallback" {
			return PlayerSpec{}, requestErr("Agent objects accept player, model and fallback")
		}
	}
	spec := PlayerSpec{}
	if spec.Player, ok = obj["player"].(string); !ok || spec.Player == "" {
		return spec, requestErr("Each agent needs a player")
	}
	if m := obj["model"]; m != nil {
		s, ok := m.(string)
		if !ok || pyStrip(s) == "" || len(s) > 256 {
			return spec, requestErr("model must be a non-empty string or null")
		}
		spec.Model = &s
	}
	if fb, ok := obj["fallback"]; ok && fb != nil {
		list, ok := fb.([]any)
		if !ok || len(list) > maxFallbacks || depth > 0 {
			return spec, requestErr("fallback must be a list of up to 3 agents (no nested fallbacks)")
		}
		for _, item := range list {
			next, err := parseSpec(item, depth+1)
			if err != nil {
				return spec, err
			}
			spec.Fallback = append(spec.Fallback, next)
		}
	}
	return spec, nil
}

// runCtl is the live coordinator of one run.
type runCtl struct {
	m       *Manager
	id      string
	kind    string
	pid     string
	project string
	base    string

	mu     sync.Mutex
	status string
	state  RunState
}

func (c *runCtl) save() {
	c.mu.Lock()
	status, state := c.status, c.state
	state.Members = append([]RunMember(nil), state.Members...)
	state.Rounds = append([]RunRound(nil), state.Rounds...)
	state.Notes = append([]string(nil), state.Notes...)
	verify := make(map[string]VerifyOutcome, len(state.Verify))
	for k, v := range state.Verify {
		verify[k] = v
	}
	state.Verify = verify
	c.mu.Unlock()
	if err := c.m.store.SaveRun(c.id, status, state); err != nil {
		log.Printf("orchestra app: saving run %s: %v", c.id, err)
	}
}

func (c *runCtl) note(format string, args ...any) {
	c.mu.Lock()
	c.state.Notes = append(c.state.Notes, fmt.Sprintf(format, args...))
	c.mu.Unlock()
	c.save()
}

func (c *runCtl) addMember(mem RunMember) int {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.state.Members = append(c.state.Members, mem)
	return len(c.state.Members) - 1
}

// StartRun creates the run's sessions and starts its coordinator. Sessions are
// created before returning, so setup problems (no git, unknown player) are reported
// to the caller instead of failing in the background.
func (m *Manager) StartRun(pid string, req RunRequest) (Run, error) {
	project, err := m.store.Project(pid)
	if err != nil {
		return Run{}, err
	}
	head, err := gitRun(project.Path, gitTimeout, "rev-parse", "--verify", "HEAD")
	if err != nil {
		return Run{}, requestErr("Runs need a git project with at least one commit")
	}
	// One run at a time per project keeps worktrees, agents and quota use bounded.
	m.runStartMu.Lock()
	defer m.runStartMu.Unlock()
	if active, err := m.store.ActiveRun(pid); err != nil {
		return Run{}, err
	} else if active != "" {
		return Run{}, conflictErr("This project already has a run in progress; wait for it or stop it first")
	}
	c := &runCtl{m: m, kind: req.Kind, pid: pid, project: project.Path, base: strings.TrimSpace(head), status: runRunning}
	c.state = RunState{Prompt: req.Prompt, MaxRounds: req.MaxRounds}
	c.state.normalize()
	headline := truncateRunes(firstLine(pyStrip(req.Prompt)), 50)

	var created []Session
	cleanup := func() {
		for _, s := range created {
			if s.Worktree != nil && filepath.Base(*s.Worktree) != "" && s.Permission != "read-only" {
				if err := m.Discard(s.ID, true); err != nil {
					log.Printf("orchestra app: discarding session %s after a failed run setup: %v", s.ID, err)
				}
			}
		}
	}
	switch req.Kind {
	case "race":
		for i, spec := range req.Entrants {
			title := fmt.Sprintf("Race %d/%d: %s", i+1, len(req.Entrants), headline)
			s, err := m.CreateIsolatedSession(pid, spec.Player, modelArg(spec.Model), "edit", title, c.base)
			if err != nil {
				cleanup()
				return Run{}, err
			}
			created = append(created, s)
			c.state.Members = append(c.state.Members, RunMember{SessionID: s.ID, Role: "entrant", Slot: i + 1,
				Player: spec.Player, Model: spec.Model, Worktree: *s.Worktree, Active: true})
		}
	case "relay":
		impl, err := m.CreateIsolatedSession(pid, req.Implementer.Player, modelArg(req.Implementer.Model), "edit",
			"Relay: "+headline, c.base)
		if err != nil {
			return Run{}, err
		}
		created = append(created, impl)
		rev, err := m.store.CreateSessionIn(pid, req.Reviewer.Player, modelArg(req.Reviewer.Model), "read-only",
			"Relay review: "+headline, &c.base, impl.Worktree)
		if err != nil {
			cleanup()
			return Run{}, err
		}
		c.state.Members = append(c.state.Members,
			RunMember{SessionID: impl.ID, Role: "implementer", Player: req.Implementer.Player, Model: req.Implementer.Model,
				Worktree: *impl.Worktree, Active: true},
			RunMember{SessionID: rev.ID, Role: "reviewer", Player: req.Reviewer.Player, Model: req.Reviewer.Model,
				Worktree: *impl.Worktree, Active: true})
	}
	run, err := m.store.CreateRun(pid, req.Kind, c.state)
	if err != nil {
		cleanup()
		return Run{}, err
	}
	c.id = run.ID
	ctx, cancel := context.WithCancel(context.Background())
	m.mu.Lock()
	if m.closed {
		m.mu.Unlock()
		cancel()
		cleanup()
		c.status = runCancelled
		c.save()
		return Run{}, conflictErr("Session manager is shutting down")
	}
	m.runs[run.ID] = cancel
	m.jobs.Add(1) // under m.mu, so Close cannot miss this job
	m.mu.Unlock()
	go func() {
		defer m.jobs.Done()
		defer func() {
			m.mu.Lock()
			delete(m.runs, run.ID)
			m.mu.Unlock()
			cancel()
		}()
		if req.Kind == "race" {
			c.race(ctx, req)
		} else {
			c.relay(ctx, req)
		}
	}()
	return run, nil
}

func modelArg(m *string) any {
	if m == nil {
		return nil
	}
	return *m
}

// CancelRun stops a running run; the current turns are cancelled.
func (m *Manager) CancelRun(id string) error {
	run, err := m.store.Run(id)
	if err != nil {
		return err
	}
	m.mu.Lock()
	cancel := m.runs[id]
	m.mu.Unlock()
	if cancel == nil {
		if run.Status == runRunning {
			return conflictErr("The run is not active in this server")
		}
		return nil
	}
	cancel()
	return nil
}

// finish records the final status unless the run was cancelled.
func (c *runCtl) finish(ctx context.Context, status string, err error) {
	c.mu.Lock()
	switch {
	case ctx.Err() != nil:
		c.status = runCancelled
	case err != nil:
		c.status = runFailed
		c.state.Error = err.Error()
	default:
		c.status = status
	}
	c.mu.Unlock()
	c.save()
}

// turnResult is what a coordinator learns from one finished turn.
type turnResult struct {
	stop      string // turn.completed stop_reason
	text      string // the assistant's text, last reviewTextBytes
	errKind   string // kind of the last error event, if any
	errorText string
}

// runTurn starts one turn and follows it to its end. Permission requests are denied
// automatically when deny is set (reviewers); otherwise the turn waits for the user
// to answer them in the session. Cancelling ctx cancels the turn.
func (m *Manager) runTurn(ctx context.Context, sid, prompt string, deny bool) (turnResult, error) {
	var res turnResult
	m.settle(sid) // a message sent by hand may just be ending
	if ctx.Err() != nil {
		return res, ctx.Err()
	}
	after, err := m.store.LastSeq(sid)
	if err != nil {
		return res, err
	}
	sub, err := m.Subscribe(sid, after)
	if err != nil {
		return res, err
	}
	defer func() { sub.Close() }()
	sent, err := m.startTurn(sid, prompt, nil)
	if err != nil {
		return res, fmt.Errorf("could not start the next turn in session %s (was it used or closed by hand?): %w", sid, err)
	}
	m.mu.Lock()
	t := m.turns[sid]
	m.mu.Unlock()
	stopTurn := func() {
		m.Cancel(sid, false)
		m.Wait(sid)
	}
	var text strings.Builder
	reconnects := 0
	for {
		next, cancel := context.WithTimeout(ctx, m.runIdle)
		rec, err := sub.Next(next)
		idle := errors.Is(next.Err(), context.DeadlineExceeded)
		cancel()
		if errors.Is(err, ErrSlowSubscriber) && ctx.Err() == nil && reconnects < maxReconnects {
			reconnects++
			sub.Close()
			if sub, err = m.Subscribe(sid, after); err != nil {
				return res, err
			}
			continue
		}
		if err != nil {
			switch {
			case ctx.Err() != nil:
				stopTurn()
			case idle:
				stopTurn()
				return res, fmt.Errorf("session %s showed no activity for %s (an unanswered approval?); its turn was stopped", sid, m.runIdle)
			}
			return res, err
		}
		after = rec.Seq
		if rec.Seq <= sent {
			continue // of a turn before this one, which ended after LastSeq was read
		}
		f := rec.Fields()
		switch f["type"] {
		case players.TextDelta:
			if s, ok := f["text"].(string); ok {
				text.WriteString(s)
			}
		case players.Error:
			res.errKind, _ = f["kind"].(string)
			res.errorText, _ = f["message"].(string)
		case players.PermissionRequested:
			if rid, ok := f["request_id"].(string); ok && deny {
				if err := m.Answer(sid, rid, false); err != nil {
					log.Printf("orchestra app: auto-denying %s in session %s: %v", rid, sid, err)
				}
			}
		case players.TurnCompleted:
			res.stop, _ = f["stop_reason"].(string)
			<-t.done // the turn releases its folder after its terminal event
			res.text = cutTail(text.String(), reviewTextBytes)
			if t.cleanupErr != nil { // a good last event is not enough: cleanup comes after it
				return res, fmt.Errorf("session %s could not confirm its cleanup; stop any leftover processes, then confirm it in that session", sid)
			}
			return res, nil
		}
	}
}

// turnWithFallback runs a turn on member, moving to the slot's fallbacks when a turn
// ends with a quota error. It returns the result and the index of the member that
// produced it.
func (c *runCtl) turnWithFallback(ctx context.Context, member int, spec PlayerSpec, prompt string, deny bool) (turnResult, int, error) {
	next := spec.Fallback
	for {
		c.mu.Lock()
		mem := c.state.Members[member]
		c.mu.Unlock()
		res, err := c.m.runTurn(ctx, mem.SessionID, prompt, deny)
		if err != nil {
			return res, member, err
		}
		if res.errKind != "quota" || len(next) == 0 {
			return res, member, nil
		}
		fb := next[0]
		next = next[1:]
		if err := c.guardFolder(member, "the fallback agent ("+fb.Player+")"); err != nil {
			return res, member, err
		}
		session, err := c.m.store.Session(mem.SessionID)
		if err != nil {
			return res, member, err
		}
		replacement, err := c.m.store.CreateSessionIn(c.pid, fb.Player, modelArg(fb.Model), session.Permission,
			session.Title+" ("+fb.Player+")", session.BaseCommit, session.Worktree)
		if err != nil {
			return res, member, err
		}
		c.mu.Lock()
		c.state.Members[member].Active = false
		c.mu.Unlock()
		member = c.addMember(RunMember{SessionID: replacement.ID, Role: mem.Role, Slot: mem.Slot, Player: fb.Player,
			Model: fb.Model, Worktree: mem.Worktree, Active: true})
		c.note("%s hit a usage limit; continuing with %s in the same worktree.", mem.Player, fb.Player)
	}
}

// turnFailed turns an unsuccessful turn into an error for the run.
func turnFailed(who string, res turnResult) error {
	if res.stop == "end_turn" {
		return nil
	}
	if res.errorText != "" {
		return fmt.Errorf("%s stopped: %s", who, res.errorText)
	}
	return fmt.Errorf("%s stopped (%s)", who, res.stop)
}

// verifyMember verifies a member's session if the project has a verify command. A
// cancelled run skips it; a verification already running finishes (bounded by the
// verify timeout).
func (c *runCtl) verifyMember(ctx context.Context, member int) {
	if ctx.Err() != nil {
		return
	}
	c.mu.Lock()
	sid := c.state.Members[member].SessionID
	c.mu.Unlock()
	session, err := c.m.store.Session(sid)
	if err != nil || !c.m.verifyConfigured(session) {
		return
	}
	run, err := c.m.startVerify(sid)
	if err != nil {
		c.note("Could not verify %s: %v", sid, err)
		return
	}
	out := run()
	c.mu.Lock()
	c.state.Verify[sid] = out
	c.mu.Unlock()
	c.save()
}

func (c *runCtl) race(ctx context.Context, req RunRequest) {
	results := make([]int, len(req.Entrants))
	errs := make([]error, len(req.Entrants))
	var wg sync.WaitGroup
	for i, spec := range req.Entrants {
		wg.Add(1)
		go func(i int, spec PlayerSpec) {
			defer wg.Done()
			res, member, err := c.turnWithFallback(ctx, i, spec, req.Prompt, false)
			results[i] = member
			if err == nil {
				err = turnFailed(fmt.Sprintf("Entrant %d (%s)", i+1, spec.Player), res)
			}
			errs[i] = err
		}(i, spec)
	}
	wg.Wait()
	if ctx.Err() != nil {
		c.finish(ctx, runCancelled, nil)
		return
	}
	finished := 0
	for i, member := range results {
		if errs[i] != nil {
			c.note("%v", errs[i])
			continue
		}
		finished++
		c.verifyMember(ctx, member)
	}
	if finished == 0 {
		c.finish(ctx, runFailed, errors.New("no entrant finished its turn"))
		return
	}
	c.finish(ctx, runDone, nil)
}

var verdictLine = regexp.MustCompile(`(?i)^VERDICT\s*:\s*(APPROVE|CHANGES)$`)

// parseVerdict reads the verdict from the reviewer's very last line outside code
// blocks: "approve", "changes", or "none". Only the last line counts, so a VERDICT
// line quoted from the diff or from a file the implementer wrote cannot decide it.
// The verdict is advice to the relay, never permission to merge.
func parseVerdict(text string) string {
	var lines []string
	fenced := false
	for _, line := range strings.Split(strings.ReplaceAll(text, "\r", ""), "\n") {
		if strings.HasPrefix(strings.TrimSpace(line), "```") {
			fenced = !fenced
			continue
		}
		if !fenced && strings.TrimSpace(line) != "" {
			lines = append(lines, line)
		}
	}
	if len(lines) == 0 {
		return "none"
	}
	last := strings.Trim(strings.TrimSpace(lines[len(lines)-1]), "*_`")
	if m := verdictLine.FindStringSubmatch(strings.TrimSpace(last)); m != nil {
		return strings.ToLower(m[1])
	}
	return "none"
}

// cutHead and cutTail shorten s to at most n bytes without splitting a character.
func cutHead(s string, n int) string {
	if len(s) <= n {
		return s
	}
	for n > 0 && !utf8.RuneStart(s[n]) {
		n--
	}
	return s[:n]
}

func cutTail(s string, n int) string {
	if len(s) <= n {
		return s
	}
	i := len(s) - n
	for i < len(s) && !utf8.RuneStart(s[i]) {
		i++
	}
	return s[i:]
}

// agentConfigNames and agentConfigDirs are files that agent CLIs load as settings,
// hooks, tool servers or trusted instructions when they start in a folder.
var (
	agentConfigNames = map[string]bool{"claude.md": true, "claude.local.md": true, "agents.md": true,
		"agents.override.md": true, "gemini.md": true, ".mcp.json": true}
	agentConfigDirs = map[string]bool{".claude": true, ".codex": true, ".gemini": true, ".agents": true,
		".agent": true, ".antigravity": true, ".cursor": true}
)

// agentConfigChanges picks, from the changed paths, the files that another agent's CLI
// would load from this folder. An agent that writes them could take over the next agent
// started there (a reviewer, a fallback), whatever that agent's own sandbox says. A
// folder listed as "dir/" counts by its own name, and so does a file or link named like
// a settings folder.
func agentConfigChanges(paths []string) []string {
	seen := map[string]bool{}
	var hits []string
	for _, p := range paths {
		parts := strings.Split(strings.ToLower(strings.TrimSuffix(strings.ReplaceAll(p, "\\", "/"), "/")), "/")
		hit := agentConfigNames[parts[len(parts)-1]]
		for _, part := range parts {
			hit = hit || agentConfigDirs[part]
		}
		if hit && !seen[p] {
			seen[p] = true
			hits = append(hits, p)
		}
	}
	return hits
}

// agentConfigPathspecs matches the tracked files agentConfigChanges would flag, at any
// depth and in any case, for Git commands that take pathspecs.
func agentConfigPathspecs() []string {
	var specs []string
	for name := range agentConfigNames {
		specs = append(specs, ":(glob,icase)**/"+name)
	}
	for dir := range agentConfigDirs {
		specs = append(specs, ":(glob,icase)**/"+dir, ":(glob,icase)**/"+dir+"/**")
	}
	sort.Strings(specs)
	return specs
}

// guardFolder refuses to start another agent in a member's folder when the work so
// far changed agent configuration files.
func (c *runCtl) guardFolder(member int, next string) error {
	c.mu.Lock()
	sid := c.state.Members[member].SessionID
	c.mu.Unlock()
	paths, err := c.m.guardPaths(sid)
	if err != nil {
		return err
	}
	if hits := agentConfigChanges(paths); len(hits) > 0 {
		return fmt.Errorf("the work changed agent configuration files (%s), which %s would load and obey; "+
			"Orchestra will not start it in that folder. Check those files yourself", strings.Join(hits, ", "), next)
	}
	return nil
}

// relayShouldStop decides, after a review, whether the relay ends. A missing verdict
// counts as a request for changes, so a confused reviewer cannot approve by silence.
func relayShouldStop(verdict string, round, max int) bool {
	return verdict == "approve" || round >= max
}

func reviewPrompt(task string, round int, d SessionDiffResult) string {
	diff := d.Diff
	if len(diff) > reviewDiffBytes {
		diff = cutHead(diff, reviewDiffBytes) + "\n[diff cut at 60 KB; read the files for the rest]"
	}
	if strings.TrimSpace(diff) == "" {
		diff = "(no changes to tracked files)"
	}
	untracked := "(none)"
	if n := len(d.Untracked); n > reviewFileNames {
		untracked = strings.Join(d.Untracked[:reviewFileNames], "\n") + fmt.Sprintf("\n[and %d more]", n-reviewFileNames)
	} else if n > 0 {
		untracked = strings.Join(d.Untracked, "\n")
	}
	task = taskCopy(task)
	return fmt.Sprintf(`You are reviewing another agent's work in this folder (review round %d). Do not edit files or run commands that change anything.

The task the implementer was given:
<task>
%s
</task>

The implementer's changes against the starting commit:
<diff>
%s
</diff>

New files (read them if they matter):
%s

Check that the change does the task correctly and safely. If something must change, list each required fix concretely. Finish your reply with exactly one line, either
VERDICT: APPROVE
or
VERDICT: CHANGES`, round, task, diff, untracked)
}

// taskCopy is the task as repeated inside later prompts, capped so those prompts
// stay well under the turn prompt limit.
func taskCopy(task string) string {
	if len(task) > reviewTaskBytes {
		return cutHead(task, reviewTaskBytes) + "\n[task cut at 32 KB]"
	}
	return task
}

// fixPrompt carries the review back to the implementer. It repeats the task, because
// a fallback agent taking over in a later round has not seen it.
func fixPrompt(task, review string) string {
	return "A reviewer checked the work in this folder against the task below and asked for changes. " +
		"Make the required fixes, keep what is already right, and say what you changed.\n\n<task>\n" +
		taskCopy(task) + "\n</task>\n\n<review>\n" + strings.TrimSpace(review) + "\n</review>"
}

// emitBus posts a coordination event to the project's engine bus so other agents and
// scripts watching .orchestra/events.jsonl see relay reviews.
func (c *runCtl) emitBus(kind model.EventType, payload map[string]any) {
	if _, err := openRuntimeLock(c.project); err != nil { // makes .orchestra ignore itself
		log.Printf("orchestra app: relay bus event: %v", err)
		return
	}
	eb, err := bus.NewEventBus(filepath.Join(c.project, ".orchestra"))
	if err == nil {
		_, err = eb.Emit(string(kind), "orchestra-relay", payload)
	}
	if err != nil {
		log.Printf("orchestra app: relay bus event: %v", err)
	}
}

func (c *runCtl) relay(ctx context.Context, req RunRequest) {
	impl, rev := 0, 1
	prompt := req.Prompt
	verdict := "none"
	for round := 1; round <= req.MaxRounds; round++ {
		res, member, err := c.turnWithFallback(ctx, impl, req.Implementer, prompt, false)
		impl = member
		if err == nil {
			err = turnFailed("The implementer", res)
		}
		if err != nil {
			c.finish(ctx, runFailed, err)
			return
		}
		c.mu.Lock()
		implSID := c.state.Members[impl].SessionID
		c.mu.Unlock()
		d, err := c.m.SessionDiff(implSID)
		if err != nil {
			c.finish(ctx, runFailed, err)
			return
		}
		if err := c.guardFolder(impl, "the reviewer"); err != nil {
			c.finish(ctx, runFailed, err)
			return
		}
		c.emitBus(model.ReviewRequest, map[string]any{"run_id": c.id, "round": round, "session_id": implSID})
		rres, member, err := c.turnWithFallback(ctx, rev, req.Reviewer, reviewPrompt(req.Prompt, round, d), true)
		rev = member
		if err == nil {
			err = turnFailed("The reviewer", rres)
		}
		if err != nil {
			c.finish(ctx, runFailed, err)
			return
		}
		verdict = parseVerdict(rres.text)
		review := cutTail(rres.text, reviewStoreBytes)
		c.mu.Lock()
		revSID := c.state.Members[rev].SessionID
		c.state.Rounds = append(c.state.Rounds, RunRound{Round: round, Implementer: implSID, Reviewer: revSID,
			Verdict: verdict, Review: review})
		c.mu.Unlock()
		c.save()
		c.emitBus(model.ReviewVerdict, map[string]any{"run_id": c.id, "round": round, "accepted": verdict == "approve",
			"reviewer": revSID})
		if relayShouldStop(verdict, round, req.MaxRounds) {
			break
		}
		prompt = fixPrompt(req.Prompt, rres.text)
	}
	if verdict != "approve" {
		c.note("The reviewer did not approve within %d round(s); review the changes yourself.", req.MaxRounds)
	}
	c.verifyMember(ctx, impl)
	c.finish(ctx, runDone, nil)
}

// KeepRaceEntry keeps one finished race entry: its work is committed and merged into
// the project, and every other entry is discarded.
func (m *Manager) KeepRaceEntry(id string, sid any) (Run, error) {
	keep, ok := sid.(string)
	if !ok || keep == "" {
		return Run{}, requestErr("session_id must name a race entry")
	}
	run, err := m.store.Run(id)
	if err != nil {
		return run, err
	}
	if run.Kind != "race" || run.Status != runDone {
		return run, conflictErr("Only a finished race can keep an entry")
	}
	var winner *RunMember
	for i := range run.State.Members {
		if run.State.Members[i].SessionID == keep && run.State.Members[i].Active {
			winner = &run.State.Members[i]
		}
	}
	if winner == nil {
		return run, requestErr("session_id is not an active entry of this race")
	}
	// Claim the run so a second Keep (another tab, a double click) cannot merge too.
	claimed, err := m.store.ClaimRun(id, runDone, runKeeping)
	if err != nil {
		return run, err
	}
	if !claimed {
		return run, conflictErr("This race is already being kept")
	}
	keepFailed := func(err error) (Run, error) {
		if _, rerr := m.store.ClaimRun(id, runKeeping, runDone); rerr != nil {
			log.Printf("orchestra app: releasing run %s after a failed keep: %v", id, rerr)
		}
		return run, err
	}
	state, err := m.ReviewState(keep)
	if err != nil {
		return keepFailed(err)
	}
	if n, _ := state["dirty"].(int); n > 0 {
		if _, err := m.Commit(keep, "Race winner: "+truncateRunes(firstLine(pyStrip(run.State.Prompt)), 60)); err != nil {
			return keepFailed(err)
		}
	}
	if _, err := m.Merge(keep); err != nil {
		return keepFailed(err)
	}
	discarded := map[string]bool{}
	for _, mem := range run.State.Members {
		if mem.SessionID == keep || discarded[mem.Worktree] || mem.Worktree == winner.Worktree {
			continue
		}
		discarded[mem.Worktree] = true
		if err := m.Discard(mem.SessionID, true); err != nil {
			run.State.Notes = append(run.State.Notes, "Could not discard "+mem.SessionID+": "+err.Error())
		}
	}
	run.State.Winner = keep
	if err := m.store.SaveRun(id, runKept, run.State); err != nil {
		return run, err
	}
	return m.store.Run(id)
}
