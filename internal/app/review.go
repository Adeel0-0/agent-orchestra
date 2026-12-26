package app

import (
	"context"
	"errors"
	"fmt"
	"log"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/Adeel0-0/agent-orchestra/internal/bus"
	"github.com/Adeel0-0/agent-orchestra/internal/config"
	"github.com/Adeel0-0/agent-orchestra/internal/gitsync"
	"github.com/Adeel0-0/agent-orchestra/internal/players"
	"github.com/Adeel0-0/agent-orchestra/internal/runner"
)

// Phase 5: isolated sessions and the review actions on them.
//
// Every action holds the folders it touches the way a turn does: no turn can start
// there while the action runs, the action refuses to start while a turn runs, and the
// folder's engine writer lock is taken so outside agents are kept out too. Git never
// trusts files inside a worktree (see sessionRepo in worktree.go).

const (
	statusMerged      = "merged"
	statusDiscarded   = "discarded"
	reviewLease       = 900 // seconds: covers a merge's git calls at their 2-minute timeouts
	defaultVerifyTime = 10 * time.Minute
	verifyOutputBytes = 8 * 1024
	maxCommitMessage  = 5000
	maxPRText         = 20000
	ghTimeout         = 90 * time.Second
)

// closedStatus reports whether a session's worktree is gone for good.
func closedStatus(status string) bool { return status == statusMerged || status == statusDiscarded }

// CreateIsolatedSession creates a session that works in its own git worktree on a new
// branch, starting from base (the project's HEAD).
func (m *Manager) CreateIsolatedSession(pid string, player, mdl, permission, title any, base string) (Session, error) {
	project, err := m.store.Project(pid)
	if err != nil {
		return Session{}, err
	}
	if base == "" {
		return Session{}, requestErr("Isolated sessions need a git project with at least one commit")
	}
	m.rememberRoute(pid) // before this session can change it
	path, branch, err := createWorktree(project.Path, m.store.Root(), pid, base)
	if err != nil {
		return Session{}, err
	}
	session, err := m.store.CreateSessionIn(pid, player, mdl, permission, title, &base, &path)
	if err != nil {
		if rmErr := removeWorktree(project.Path, worktreeRoot(m.store.Root()), path, branch, true, false); rmErr != nil {
			log.Printf("orchestra app: removing unused worktree %s: %v", path, rmErr)
		}
		return Session{}, err
	}
	return session, nil
}

// hold reserves folders for one review action of sid. The returned function releases
// them. It fails while a turn or another action of the session runs, or while
// anything else holds one of the folders.
func (m *Manager) hold(sid string, leaseSeconds int, folders ...string) (func(), error) {
	h, err := m.holdFolders(sid, leaseSeconds, folders...)
	if err != nil {
		return nil, err
	}
	return h.release, nil
}

// folderHold is a review action's reservation of its folders.
type folderHold struct {
	release func() // ends the action and releases the writer locks
	// keepLocked ends the action but keeps, and extends, the writer locks, as after a
	// failed turn: something the action started may still be running.
	keepLocked func()
}

func (m *Manager) holdFolders(sid string, leaseSeconds int, folders ...string) (*folderHold, error) {
	m.settle(sid)
	m.startMu.Lock()
	defer m.startMu.Unlock()
	m.mu.Lock()
	closed, t, busy := m.closed, m.turns[sid], m.holds[sid] != nil
	m.mu.Unlock()
	if closed {
		return nil, conflictErr("Session manager is shutting down")
	}
	if t != nil && t.running() {
		return nil, conflictErr("Wait for the running turn to finish, or stop it first")
	}
	if busy {
		return nil, conflictErr("Another review action is already running in this session")
	}
	// Turns and blocked sessions are compared by resolved path, so holds must be too:
	// a data folder reached through a link would otherwise never match.
	resolved := make([]string, len(folders))
	for i, folder := range folders {
		path, err := resolveStrict(folder)
		if err != nil {
			return nil, requestErr("The session or project folder is missing or inaccessible")
		}
		resolved[i] = path
	}
	owner := "review-" + sid + "-" + m.launch
	var leases []lease
	releaseAll := func() {
		for _, ls := range leases {
			if _, err := os.Stat(ls.dir); err != nil {
				continue // the folder was deleted with the worktree (discard, merge)
			}
			if _, err := ls.lock.Release(ls.owner, false); err != nil {
				log.Printf("orchestra app: writer lock release failed for session %s: %v", sid, err)
			}
		}
	}
	for _, folder := range resolved {
		if err := m.checkOverlap(folder); err != nil {
			releaseAll()
			return nil, err
		}
		lock, err := openRuntimeLock(folder)
		if err != nil {
			releaseAll()
			return nil, err
		}
		ok, err := lock.Acquire(sid, owner, "local app review", leaseSeconds, false)
		if err != nil || !ok {
			releaseAll()
			if err == nil {
				err = conflictErr("The folder's writer lock is held by another agent")
			}
			return nil, err
		}
		leases = append(leases, lease{lock: lock, owner: owner, dir: filepath.Join(folder, ".orchestra")})
	}
	m.mu.Lock()
	m.holds[sid] = resolved
	m.mu.Unlock()
	var once sync.Once
	end := func(keep bool) {
		once.Do(func() {
			m.mu.Lock()
			delete(m.holds, sid)
			m.mu.Unlock()
			if !keep {
				releaseAll()
				return
			}
			for _, ls := range leases {
				if !renewLease(ls, blockedLeaseSecond) {
					log.Printf("orchestra app: could not extend the writer lease of blocked session %s; only Orchestra itself still blocks its folder", sid)
				}
			}
		})
	}
	return &folderHold{release: func() { end(false) }, keepLocked: func() { end(true) }}, nil
}

// openRuntimeLock opens folder's engine writer lock and makes sure the .orchestra
// runtime folder ignores itself, so lock files never show up as untracked changes in
// the user's repository or in commits. A .orchestra that is a link (which an agent
// could plant to redirect lock writes elsewhere) is refused.
func openRuntimeLock(folder string) (*bus.LockManager, error) {
	dir := filepath.Join(folder, ".orchestra")
	if info, err := os.Lstat(dir); err == nil &&
		(info.Mode()&(os.ModeSymlink|os.ModeIrregular) != 0 || !info.IsDir()) {
		return nil, conflictErr("The folder's .orchestra entry is not a plain folder; remove it and try again")
	}
	lock, err := bus.NewLockManager(dir)
	if err != nil {
		return nil, err
	}
	ignore := filepath.Join(dir, ".gitignore")
	if _, err := os.Lstat(ignore); errors.Is(err, os.ErrNotExist) {
		if err := os.WriteFile(ignore, []byte(runtimeIgnore), 0o644); err != nil {
			log.Printf("orchestra app: could not write %s: %v", ignore, err)
		}
	}
	return lock, nil
}

// isolated loads a session that has a live worktree, plus its project folder.
func (m *Manager) isolated(sid string) (Session, string, error) {
	session, err := m.store.Session(sid)
	if err != nil {
		return session, "", err
	}
	if session.Worktree == nil || *session.Worktree == "" {
		return session, "", requestErr("Review actions need an isolated session")
	}
	if closedStatus(session.Status) {
		return session, "", conflictErr("This session was already " + session.Status)
	}
	project, err := m.store.Project(session.ProjectID)
	if err != nil {
		return session, "", err
	}
	if _, err := os.Stat(*session.Worktree); err != nil {
		return session, "", requestErr("The session's worktree folder is missing")
	}
	return session, project.Path, nil
}

// repoFor opens an isolated session's worktree and checks it is still on its branch.
func repoFor(session Session, project string) (*sessionRepo, error) {
	repo, err := openSessionRepo(project, *session.Worktree)
	if err != nil {
		return nil, err
	}
	return repo, repo.onBranch()
}

// ReviewState describes what the review buttons can do right now.
func (m *Manager) ReviewState(sid string) (map[string]any, error) {
	session, err := m.store.Session(sid)
	if err != nil {
		return nil, err
	}
	project, err := m.store.Project(session.ProjectID)
	if err != nil {
		return nil, err
	}
	cfg, _ := config.Load(project.Path)
	state := map[string]any{
		"isolated": session.Worktree != nil && *session.Worktree != "", "status": session.Status,
		"verify_command": cfg.Pipeline.VerifyCommand, "branch": nil, "target_branch": nil,
		"ahead": nil, "dirty": nil, "has_remote": false, "gh_available": false, "problem": nil,
	}
	if !state["isolated"].(bool) || closedStatus(session.Status) {
		return state, nil
	}
	repo, err := repoFor(session, project.Path)
	if repo != nil {
		state["branch"] = repo.branch
	}
	if err != nil {
		state["problem"] = err.Error()
		return state, nil
	}
	pgit := projectGit(project.Path)
	if target, err := currentBranch(pgit); err == nil && target != "HEAD" {
		state["target_branch"] = target
		if n, err := aheadCount(pgit, target, repo.branch); err == nil {
			state["ahead"] = n
		}
	}
	if changed, err := changedPaths(repo.git); err == nil {
		state["dirty"] = len(changed)
	}
	_, remoteErr := pgit(gitTimeout, "remote", "get-url", "--end-of-options", remoteName(cfg))
	state["has_remote"] = remoteErr == nil
	_, ghErr := exec.LookPath("gh")
	state["gh_available"] = ghErr == nil
	return state, nil
}

func remoteName(cfg config.Config) string {
	if cfg.Git.Remote != "" {
		return cfg.Git.Remote
	}
	return "origin"
}

// Commit stages everything the session changed (except .orchestra/) and commits it
// on the session branch.
func (m *Manager) Commit(sid string, message any) (map[string]any, error) {
	msg, ok := message.(string)
	if !ok || pyStrip(msg) == "" || len(msg) > maxCommitMessage {
		return nil, requestErr("message must contain 1 to 5000 characters")
	}
	session, project, err := m.isolated(sid)
	if err != nil {
		return nil, err
	}
	release, err := m.hold(sid, reviewLease, *session.Worktree)
	if err != nil {
		return nil, err
	}
	defer release()
	repo, err := repoFor(session, project)
	if err != nil {
		return nil, err
	}
	if _, err := repo.git(gitWriteTimeout, "add", "-A", "--", ".", ":(exclude).orchestra"); err != nil {
		return nil, conflictErr("Staging failed: " + err.Error())
	}
	staged, err := repo.git(gitTimeout, "diff", "--cached", "--name-only", "-z")
	if err != nil {
		return nil, err
	}
	if strings.Trim(staged, "\x00") == "" {
		return nil, conflictErr("Nothing to commit: the session has no changes")
	}
	// A git repository the agent created inside its worktree would be committed as a
	// submodule, and later git commands could run under that repository's config.
	raw, err := repo.git(gitTimeout, "diff", "--cached", "--raw", "--no-abbrev")
	if err != nil {
		return nil, err
	}
	var nested []string
	for _, line := range strings.Split(raw, "\n") {
		if fields := strings.Fields(line); len(fields) >= 6 && (fields[0] == ":160000" || fields[1] == "160000") {
			nested = append(nested, fields[len(fields)-1])
		}
	}
	if len(nested) > 0 {
		repo.git(gitWriteTimeout, "reset", "-q")
		return nil, conflictErr("The session contains a nested git repository (" + strings.Join(nested, ", ") +
			"); delete its .git folder, or move it out of the session, before committing")
	}
	if _, err := repo.git(gitWriteTimeout, "commit", "-q", "-m", msg); err != nil {
		return nil, conflictErr("Commit failed: " + err.Error())
	}
	head, err := repo.git(gitTimeout, "rev-parse", "--short", "HEAD")
	if err != nil {
		return nil, err
	}
	commit := strings.TrimSpace(head)
	m.publishQuiet(sid, map[string]any{"type": "review.committed", "commit": commit,
		"message": "Committed " + commit + ": " + firstLine(pyStrip(msg))})
	return map[string]any{"commit": commit}, nil
}

// Discard deletes the session's worktree, its uncommitted work and its branch. It
// works even when the worktree was damaged, and only ever deletes the branch
// Orchestra created for the session.
func (m *Manager) Discard(sid string, confirm any) error {
	if confirm != true {
		return requestErr("Discarding deletes the session's work; repeat with confirm=true")
	}
	session, project, err := m.isolated(sid)
	if err != nil {
		return err
	}
	wt := *session.Worktree
	release, err := m.hold(sid, reviewLease, wt)
	if err != nil {
		return err
	}
	defer release() // releasing a lock whose folder is gone is a no-op
	branch := branchPrefix + filepath.Base(wt)
	_, linkErr := openSessionRepo(project, wt)
	damaged := errors.Is(linkErr, errForgedLink)
	if err := removeWorktree(project, worktreeRoot(m.store.Root()), wt, branch, true, damaged); err != nil {
		return conflictErr("Could not fully remove the worktree: " + err.Error())
	}
	if err := m.store.UpdateSession(sid, map[string]any{"status": statusDiscarded}); err != nil {
		return err
	}
	// Other sessions on this worktree (a relay reviewer, a fallback agent) lost it too.
	if err := m.store.CloseSessionsIn(wt, statusDiscarded); err != nil {
		return err
	}
	m.publishQuiet(sid, map[string]any{"type": "review.discarded", "message": "Session discarded: worktree and branch deleted."})
	return nil
}

// mergeArgs is the git command that brings the session branch into the project's
// current branch. --no-ff keeps one merge commit per session, so a session can be
// found and reverted as a unit.
func mergeArgs(branch, message string) []string {
	return []string{"merge", "--no-ff", "--no-edit", "-m", message, "--end-of-options", "refs/heads/" + branch}
}

// Merge merges the session branch into the project's current branch, then removes
// the worktree and branch. A conflict aborts the merge and changes nothing.
func (m *Manager) Merge(sid string) (map[string]any, error) {
	session, project, err := m.isolated(sid)
	if err != nil {
		return nil, err
	}
	wt := *session.Worktree
	release, err := m.hold(sid, reviewLease, wt, project)
	if err != nil {
		return nil, err
	}
	defer release()
	repo, err := repoFor(session, project)
	if err != nil {
		return nil, err
	}
	fail := func(msg string) (map[string]any, error) { return nil, conflictErr(msg) }
	if changed, err := changedPaths(repo.git); err != nil || len(changed) > 0 {
		return fail("Commit or discard the session's uncommitted changes before merging")
	}
	pgit := projectGit(project)
	target, err := currentBranch(pgit)
	if err != nil || target == "HEAD" {
		return fail("The project has no checked-out branch to merge into")
	}
	if changed, err := changedPaths(pgit); err != nil || len(changed) > 0 {
		return fail("The project folder has uncommitted changes; commit or stash them before merging")
	}
	if n, err := aheadCount(pgit, target, repo.branch); err != nil || n == 0 {
		return fail("Nothing to merge: the session branch has no new commits")
	}
	msg := fmt.Sprintf("Merge %s: %s", repo.branch, session.Title)
	if _, err := pgit(gitWriteTimeout, mergeArgs(repo.branch, msg)...); err != nil {
		reason := err.Error()
		pgit(gitWriteTimeout, "merge", "--abort")
		return fail("Merge stopped with a conflict, nothing was changed: " + reason)
	}
	head, _ := pgit(gitTimeout, "rev-parse", "--short", "HEAD")
	result := map[string]any{"commit": strings.TrimSpace(head), "target_branch": target}
	note := fmt.Sprintf("Merged %s into %s.", repo.branch, target)
	if err := removeWorktree(project, worktreeRoot(m.store.Root()), wt, repo.branch, false, false); err != nil {
		note += " Cleanup left something behind: " + err.Error()
	}
	if err := m.store.UpdateSession(sid, map[string]any{"status": statusMerged}); err != nil {
		return nil, err
	}
	if err := m.store.CloseSessionsIn(wt, statusMerged); err != nil {
		return nil, err
	}
	m.publishQuiet(sid, map[string]any{"type": "review.merged", "commit": result["commit"],
		"target_branch": target, "message": note})
	return result, nil
}

// OpenPR pushes the session branch and opens a pull request with the GitHub CLI.
// Both run in the project folder, with the user's credentials. No file in the worktree
// decides where the branch is pushed, but a session can change the remote, which all
// worktrees share: a change needs the user's agreement, given in confirm (checkRoute).
func (m *Manager) OpenPR(sid string, title, body, confirm any) (map[string]any, error) {
	session, project, err := m.isolated(sid)
	if err != nil {
		return nil, err
	}
	prTitle, ok := optionalText(title, session.Title)
	if !ok {
		return nil, requestErr("title must contain 1 to 20000 characters")
	}
	prBody, ok := optionalText(body, "Opened from an Agent Orchestra session.")
	if !ok {
		return nil, requestErr("body must contain 1 to 20000 characters")
	}
	release, err := m.hold(sid, reviewLease, *session.Worktree)
	if err != nil {
		return nil, err
	}
	defer release()
	repo, err := repoFor(session, project)
	if err != nil {
		return nil, err
	}
	cfg, _ := config.Load(project)
	remote := remoteName(cfg)
	pgit := projectGit(project)
	if _, err := pgit(gitTimeout, "remote", "get-url", "--end-of-options", remote); err != nil {
		return nil, conflictErr("The project has no '" + remote + "' remote to push to")
	}
	if changed, err := changedPaths(repo.git); err != nil || len(changed) > 0 {
		return nil, conflictErr("Commit or discard the session's uncommitted changes before opening a pull request")
	}
	target, err := currentBranch(pgit)
	if err != nil || target == "HEAD" {
		return nil, conflictErr("The project has no checked-out branch to target")
	}
	if n, err := aheadCount(pgit, target, repo.branch); err != nil || n == 0 {
		return nil, conflictErr("Nothing to propose: the session branch has no new commits")
	}
	check := func() (gitsync.Route, error) {
		route, err := projectRoute(project, remote)
		if err != nil {
			return gitsync.Route{}, conflictErr("Could not read where the project pushes: " + err.Error())
		}
		return route, m.checkRoute(session.ProjectID, route, confirm)
	}
	route, err := check()
	if err != nil {
		return nil, err
	}
	pushErr := pushAlong(project, remote, "refs/heads/"+repo.branch, route)
	// That took time, and gh reads the settings again. A push that was refused because they
	// changed is this question too.
	_, err = check()
	var ask *ConfirmError
	if pushErr != nil && !errors.As(err, &ask) {
		return nil, conflictErr("Push failed: " + pushErr.Error())
	}
	if err != nil {
		return nil, err
	}
	out, err := m.prCommand(project, "pr", "create", "--head", repo.branch, "--base", target, "--title", prTitle, "--body", prBody)
	if err != nil {
		return nil, err
	}
	url := lastLine(out)
	m.publishQuiet(sid, map[string]any{"type": "review.pr", "url": url, "message": "Opened pull request " + url})
	return map[string]any{"url": url}, nil
}

func optionalText(v any, fallback string) (string, bool) {
	if v == nil {
		return fallback, true
	}
	s, ok := v.(string)
	return s, ok && pyStrip(s) != "" && len(s) <= maxPRText
}

// pushAlong pushes ref to the project's remote, and to no other address than those in route.
// None of the project's hooks run.
func pushAlong(project, remote, ref string, route gitsync.Route) error {
	dir, err := projectGit(project)(gitTimeout, "rev-parse", "--path-format=absolute", "--git-common-dir")
	if err != nil {
		return err
	}
	guard, err := gitsync.NewPushGuard(strings.TrimSpace(dir), "", route)
	if err != nil {
		return err
	}
	defer guard.Close()
	_, err = gitRunWith(project, gitWriteTimeout, guard.Config(), guard.Env,
		append(guard.Push(), "--end-of-options", remote, ref+":"+ref)...)
	return err
}

// runGH runs the GitHub CLI without prompts.
func runGH(cwd string, args ...string) (string, error) {
	path, err := exec.LookPath("gh")
	if err != nil {
		return "", requestErr("The GitHub CLI (gh) is not installed")
	}
	ctx, cancel := context.WithTimeout(context.Background(), ghTimeout)
	defer cancel()
	cmd := exec.CommandContext(ctx, path, args...)
	if err := shimGuard(cmd); err != nil {
		return "", conflictErr(err.Error())
	}
	cmd.Dir = cwd
	cmd.WaitDelay = 2 * time.Second
	cmd.Env = append(os.Environ(), "GH_PROMPT_DISABLED=1", "GIT_TERMINAL_PROMPT=0")
	stdout := &capWriter{limit: 64 * 1024, full: func() {}}
	stderr := &capWriter{limit: 64 * 1024, full: func() {}}
	cmd.Stdout, cmd.Stderr = stdout, stderr
	err = cmd.Run()
	if errors.Is(ctx.Err(), context.DeadlineExceeded) {
		return "", conflictErr("gh timed out")
	}
	if err != nil {
		return "", conflictErr("gh failed: " + gitsync.HideCredentials(lastLine(decodeReplace(stderr.buf))))
	}
	return decodeReplace(stdout.buf), nil
}

// Verify runs the project's pipeline.verify_command in the session's folder in the
// background and publishes verify.started and verify.result. The command comes from
// the project folder's orchestra.json, not the worktree's, so an agent cannot change
// what Verify runs by editing its own copy. Verification runs the session's code (its
// tests), so it is only as safe as that code.
func (m *Manager) Verify(sid string) error {
	run, err := m.startVerify(sid)
	if err != nil {
		return err
	}
	m.jobs.Add(1)
	go func() {
		defer m.jobs.Done()
		run()
	}()
	return nil
}

// verifyConfigured reports whether the session's project has a verify command.
func (m *Manager) verifyConfigured(session Session) bool {
	project, err := m.store.Project(session.ProjectID)
	if err != nil {
		return false
	}
	cfg, err := config.Load(project.Path)
	return err == nil && cfg.Pipeline.VerifyCommand != nil && pyStrip(*cfg.Pipeline.VerifyCommand) != ""
}

// startVerify validates, holds the folder and publishes verify.started. The returned
// function runs the command, publishes verify.result, releases the folder and returns
// the outcome; it must be called exactly once.
func (m *Manager) startVerify(sid string) (func() VerifyOutcome, error) {
	session, err := m.store.Session(sid)
	if err != nil {
		return nil, err
	}
	if closedStatus(session.Status) {
		return nil, conflictErr("This session was already " + session.Status)
	}
	project, err := m.store.Project(session.ProjectID)
	if err != nil {
		return nil, err
	}
	cfg, err := config.Load(project.Path)
	if err != nil {
		return nil, requestErr("orchestra.json could not be read: " + err.Error())
	}
	if cfg.Pipeline.VerifyCommand == nil || pyStrip(*cfg.Pipeline.VerifyCommand) == "" {
		return nil, requestErr("Set pipeline.verify_command in the project's orchestra.json to use Verify")
	}
	command := *cfg.Pipeline.VerifyCommand
	folder, err := m.folderOf(session)
	if err != nil {
		return nil, err
	}
	timeout := m.verifyTimeout
	h, err := m.holdFolders(sid, int(timeout/time.Second)+60, folder)
	if err != nil {
		return nil, err
	}
	// Saved before anything starts, so a crash during Verify leaves the folder blocked.
	if err := m.store.BeginCleanup(sid); err != nil {
		h.release()
		return nil, err
	}
	m.publishQuiet(sid, map[string]any{"type": "verify.started", "command": command,
		"message": "Verifying: " + command})
	return func() VerifyOutcome {
		// cmd.exe would otherwise run a planted npm.cmd or go.bat from the folder
		// before the real tool on PATH.
		env := map[string]string{"NoDefaultCurrentDirectoryInExePath": "1"}
		res := m.runVerify(folder, command, runner.Options{Cwd: folder, Timeout: timeout, Env: env, Ctx: m.closing})
		if m.endVerifyCleanup(sid, res.Cleanup) {
			h.release()
		} else {
			h.keepLocked()
		}
		output := strings.TrimSpace(res.Stdout + "\n" + res.Stderr)
		if len(output) > verifyOutputBytes {
			output = "[earlier output cut]\n" + output[len(output)-verifyOutputBytes:]
		}
		msg := fmt.Sprintf("Verification passed in %.1fs", res.DurationSeconds)
		switch {
		case res.Cleanup != nil:
			msg = fmt.Sprintf("Verification could not confirm that its processes stopped (exit %d) in %.1fs", res.ExitCode, res.DurationSeconds)
		case !res.Success:
			msg = fmt.Sprintf("Verification failed (exit %d) in %.1fs", res.ExitCode, res.DurationSeconds)
		}
		m.publishQuiet(sid, map[string]any{"type": "verify.result", "ok": res.Success, "exit_code": res.ExitCode,
			"duration_seconds": res.DurationSeconds, "command": command, "output": output, "message": msg})
		return VerifyOutcome{OK: res.Success, Message: msg}
	}, nil
}

// endVerifyCleanup unblocks the session if Verify's processes are confirmed stopped,
// and reports whether it did. Otherwise, or if that cannot be saved, the session is
// cleanup_failed and stays blocked until the user confirms, as after a turn.
func (m *Manager) endVerifyCleanup(sid string, cleanupErr error) bool {
	if cleanupErr == nil {
		if err := m.store.EndCleanup(sid); err == nil {
			return true
		} else {
			cleanupErr = fmt.Errorf("saving the end of Verify: %w", err)
		}
	}
	log.Printf("orchestra app: Verify cleanup failed for session %s: %v", sid, cleanupErr)
	if err := m.store.EndTurn(sid, "cleanup_failed", false); err != nil {
		log.Printf("orchestra app: status update failed for session %s: %v", sid, err)
	}
	m.publishQuiet(sid, players.ErrorEvent("Verify cleanup failed; the folder is blocked until leftover processes are stopped and confirmed.").ToMap())
	return false
}

// SessionDiffResult is a session's changes against its starting commit.
type SessionDiffResult struct {
	Base      string // "" when the folder had no git base
	Diff      string
	Untracked []string
	Truncated bool
}

// SessionDiff is the session's uncommitted and committed changes against its base
// commit. An isolated session's repository is pinned (see sessionRepo); a closed
// session's worktree is gone, so its diff is empty.
func (m *Manager) SessionDiff(sid string) (SessionDiffResult, error) {
	out := SessionDiffResult{Untracked: []string{}}
	t, err := m.diffTarget(sid)
	if err != nil || t.base == "" {
		return out, err
	}
	out.Base = t.base
	if t.closed {
		return out, nil
	}
	cwd, pin := t.cwd, t.pin
	diff, truncated, err := gitRead(cwd, gitOutputLimit, append(pin, "diff", "--no-ext-diff", "--no-textconv", out.Base, "--")...)
	if err != nil {
		return out, err
	}
	untracked, more, err := gitRead(cwd, gitOutputLimit, append(pin, "ls-files", "--others", "--exclude-standard", "-z")...)
	if err != nil {
		return out, err
	}
	if diff == nil {
		return out, requestErr("Git diff is unavailable; the saved base may no longer exist")
	}
	out.Diff, out.Truncated = *diff, truncated || more
	if untracked != nil {
		for _, name := range strings.Split(*untracked, "\x00") {
			if name != "" {
				out.Untracked = append(out.Untracked, name)
			}
		}
	}
	return out, nil
}

// diffTarget is what a session's changes are measured in: its base commit, its folder,
// and the Git arguments that pin a worktree to its repository.
type diffTarget struct {
	base, cwd string
	pin       []string
	closed    bool // a closed session's folder is not read
}

func (m *Manager) diffTarget(sid string) (diffTarget, error) {
	var t diffTarget
	session, err := m.store.Session(sid)
	if err != nil {
		return t, err
	}
	if session.BaseCommit == nil || *session.BaseCommit == "" {
		return t, nil
	}
	t.base = *session.BaseCommit
	if t.closed = closedStatus(session.Status); t.closed {
		return t, nil
	}
	if t.cwd, err = m.folderOf(session); err != nil {
		return t, err
	}
	if session.Worktree != nil && *session.Worktree != "" {
		project, err := m.store.Project(session.ProjectID)
		if err != nil {
			return t, err
		}
		repo, err := openSessionRepo(project.Path, t.cwd)
		if err != nil {
			return t, err
		}
		t.pin = repo.args()
	}
	return t, nil
}

// guardWalkLimit caps the files guardPaths reads inside folders Git lists whole.
const guardWalkLimit = 200_000

// guardPaths lists every path that changed in a session's folder since its base, for
// the agent-settings guard: tracked changes (staged, unstaged or committed; both names
// of a rename), untracked files, and ignored files. Names come NUL-separated, so none is
// quoted, and taken as they are, not decoded, so a name that is not UTF-8 still names
// its file. Git lists a wholly ignored folder, a nested repository and a staged one as the
// folder alone; those folders are read file by file (links are not followed, nested
// ".git" folders are skipped). The diff doesn't look inside nested repositories, so
// their configuration runs nothing. A tracked agent-settings file that Git was told not
// to check (assume-unchanged or skip-worktree) fails the guard, since its edits would
// not show. The list is complete or an error: a cut or failed listing must not pass.
func (m *Manager) guardPaths(sid string) ([]string, error) {
	t, err := m.diffTarget(sid)
	if err != nil || t.base == "" || t.closed {
		return nil, err
	}
	list := func(args ...string) ([]string, error) {
		out, truncated, err := gitReadRaw(t.cwd, gitOutputLimit, append(t.pin, args...)...)
		if err != nil {
			return nil, err
		}
		if out == nil {
			return nil, requestErr("Git could not list the changed files; the saved base may no longer exist")
		}
		if truncated {
			return nil, requestErr("Too many changed files to check for agent settings")
		}
		var names []string
		for _, name := range strings.Split(*out, "\x00") {
			if name != "" {
				names = append(names, name)
			}
		}
		return names, nil
	}
	var paths []string
	for _, args := range [][]string{
		{"diff", "--name-only", "-z", "--no-renames", "--ignore-submodules=dirty", t.base, "--"},
		{"ls-files", "--others", "--exclude-standard", "-z"},
		{"ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"},
	} {
		names, err := list(args...)
		if err != nil {
			return nil, err
		}
		paths = append(paths, names...)
	}
	flagged, err := list(append([]string{"ls-files", "-v", "-z", "--"}, agentConfigPathspecs()...)...)
	if err != nil {
		return nil, err
	}
	for _, entry := range flagged {
		if tag, name, ok := strings.Cut(entry, " "); ok && (tag == "S" || strings.ToLower(tag) == tag) {
			paths = append(paths, name)
		}
	}
	gone, err := list("diff", "--name-only", "-z", "--no-renames", "--ignore-submodules=dirty", "--diff-filter=D", t.base, "--")
	if err != nil {
		return nil, err
	}
	deleted := map[string]bool{}
	for _, name := range gone {
		deleted[name] = true
	}
	return walkGuardFolders(t.cwd, paths, deleted)
}

// walkGuardFolders adds the files inside every listed path that is a folder on disk.
// A listed path missing from disk is skipped only if Git reports it deleted: anything
// else missing (a folder Git listed, a nested repository, a name the file system holds
// in another form) can't be read, so the guard refuses. A name holding U+FFFD always
// refuses: Git for Windows writes U+FFFD for a name it could not convert, so the real
// folder can't be named, and a decoy may hold the same name.
func walkGuardFolders(cwd string, paths []string, deleted map[string]bool) ([]string, error) {
	out := append([]string(nil), paths...)
	for _, p := range paths {
		// The character itself, not a byte that fails to decode (ContainsRune would match
		// those too): on Linux and macOS a name that isn't UTF-8 names its file exactly.
		// On Windows such a name refuses too, since Go would look up U+FFFD in place of
		// its bad bytes (Git never writes one there; this is a backstop).
		if strings.Contains(p, "\uFFFD") || runtime.GOOS == "windows" && !utf8.ValidString(p) {
			return nil, requestErr("Could not check " + p + " for agent settings")
		}
		root := filepath.Join(cwd, filepath.FromSlash(strings.TrimSuffix(p, "/")))
		info, err := os.Lstat(root)
		if errors.Is(err, os.ErrNotExist) && deleted[p] {
			continue // a deleted file
		}
		if err != nil {
			return nil, requestErr("Could not check " + p + " for agent settings")
		}
		if !info.IsDir() {
			continue
		}
		err = filepath.WalkDir(root, func(path string, d os.DirEntry, err error) error {
			if err != nil {
				return err
			}
			if path == root {
				return nil
			}
			if d.IsDir() && d.Name() == ".git" {
				return filepath.SkipDir
			}
			if len(out) >= guardWalkLimit {
				return errGuardWalkLimit
			}
			rel, err := filepath.Rel(cwd, path)
			if err != nil {
				return err
			}
			out = append(out, filepath.ToSlash(rel))
			return nil
		})
		if errors.Is(err, errGuardWalkLimit) {
			return nil, requestErr("Too many changed files to check for agent settings")
		}
		if err != nil {
			return nil, requestErr("Could not check " + p + " for agent settings")
		}
	}
	return out, nil
}

var errGuardWalkLimit = errors.New("guard walk limit")

// WaitJobs blocks until background review jobs (Verify) have finished.
func (m *Manager) WaitJobs() { m.jobs.Wait() }
