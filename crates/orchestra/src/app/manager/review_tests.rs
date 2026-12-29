//! The review actions, ported from Go's `internal/app/review_test.go`. Each test names
//! the Go test it matches. Expected texts are Go's, from `internal/app/review.go`.

use std::fs;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::*;
use crate::app::manager::isolated::tests::{Review, read, worktree};
use crate::app::worktree::tests::{git, write_file};
use crate::core::bus::LockManager;
use crate::players::TURN_COMPLETED;

fn s(text: &str) -> Value {
    Value::String(text.to_owned())
}

#[track_caller]
pub(in crate::app::manager) fn conflict_text<T: std::fmt::Debug>(
    result: Result<T, ApiError>,
) -> String {
    match result {
        Err(ApiError::Conflict(text)) => text,
        other => panic!("want a conflict, got {other:?}"),
    }
}

#[track_caller]
pub(in crate::app::manager) fn request_text<T: std::fmt::Debug>(
    result: Result<T, ApiError>,
) -> String {
    match result {
        Err(ApiError::Request(text)) => text,
        other => panic!("want a request error, got {other:?}"),
    }
}

fn branch(session: &Session) -> String {
    git(&worktree(session), &["rev-parse", "--abbrev-ref", "HEAD"])
}

pub(in crate::app::manager) fn writer(folder: &Path) -> LockManager {
    LockManager::new(&folder.join(".orchestra").to_string_lossy()).unwrap()
}

/// Go: `TestCommitThenMergeBackClosesTheSession`.
#[test]
fn commit_then_merge_back_closes_the_session() {
    let Some(f) = Review::new("commit_then_merge_back_closes_the_session") else {
        return;
    };
    let session = f.isolated();
    let (sid, wt) = (&session.id, worktree(&session));
    f.start(sid, "work").unwrap(); // leaves .orchestra lock files behind
    f.finish_turn(sid);
    write_file(&wt.join("greeting.txt"), "hello, merged\n");
    write_file(&wt.join("new.txt"), "new file\n");
    for bad in [s("  "), Value::Null, s(&"x".repeat(5001))] {
        assert_eq!(
            request_text(f.manager.commit(sid, &bad)),
            "message must contain 1 to 5000 characters"
        );
    }
    let committed = f.manager.commit(sid, &s("Say merged\n\nbody")).unwrap();
    let commit = git(&wt, &["rev-parse", "--short", "HEAD"]);
    assert_eq!(committed, Map::from([("commit".to_owned(), s(&commit))]));
    let files = git(&wt, &["show", "--name-only", "--format=", "HEAD"]);
    assert_eq!(files, "greeting.txt\nnew.txt");
    assert_eq!(
        f.events(sid, "review.committed")[0].get("message"),
        Some(&s(&format!("Committed {commit}: Say merged")))
    );
    assert_eq!(
        conflict_text(f.manager.commit(sid, &s("nothing left"))),
        "Nothing to commit: the session has no changes"
    );

    let (branch, project) = (branch(&session), &f.project);
    // Another session on the same worktree (a relay reviewer) closes with it.
    let reviewer = with_store(&f.store, |st| {
        let (player, mode) = (s("claude"), s("edit"));
        let new = crate::store::NewSession {
            player: &player,
            model: &Value::Null,
            effort: &Value::Null,
            permission: &mode,
            title: &Value::Null,
        };
        st.create_session_in(&f.pid, &new, None, session.worktree.as_deref())
    })
    .unwrap();
    let merged = f.manager.merge(sid).unwrap();
    let head = git(project, &["rev-parse", "--short", "HEAD"]);
    assert_eq!(merged.get("commit"), Some(&s(&head)));
    assert_eq!(merged.get("target_branch"), Some(&s("main")));
    assert_eq!(read(&project.join("greeting.txt")), "hello, merged\n");
    let subject = git(project, &["log", "-1", "--format=%s"]);
    assert_eq!(subject, format!("Merge {branch}: {}", session.title));
    let parents = git(project, &["log", "-1", "--format=%P"]);
    assert_eq!(parents.split(' ').count(), 2, "not a merge commit");
    assert!(!wt.exists(), "worktree still exists after merge");
    assert_eq!(git(project, &["branch", "--list", &branch]), "");
    assert_eq!(f.status(sid), "merged");
    assert_eq!(f.status(&reviewer.id), "merged");
    assert_eq!(
        f.events(sid, "review.merged")[0].get("message"),
        Some(&s(&format!("Merged {branch} into main.")))
    );
    conflict_text(f.start(sid, "more"));
    assert!(!writer(project).is_locked(), "the project's lock was kept");
    assert_eq!(
        conflict_text(f.manager.commit(sid, &s("late"))),
        "This session was already merged"
    );
}

/// Go: `TestMergeRefusesUncommittedWorkDirtyProjectAndConflicts`.
#[test]
fn merge_refuses_uncommitted_work_dirty_project_and_conflicts() {
    let Some(f) = Review::new("merge_refuses_uncommitted_work_dirty_project_and_conflicts") else {
        return;
    };
    let session = f.isolated();
    let (sid, wt, project) = (&session.id, worktree(&session), &f.project);
    assert_eq!(
        conflict_text(f.manager.merge(sid)),
        "Nothing to merge: the session branch has no new commits"
    );
    write_file(&wt.join("greeting.txt"), "from session\n");
    assert_eq!(
        conflict_text(f.manager.merge(sid)),
        "Commit or discard the session's uncommitted changes before merging"
    );
    f.manager.commit(sid, &s("session edit")).unwrap();

    write_file(&project.join("greeting.txt"), "uncommitted in project\n");
    assert_eq!(
        conflict_text(f.manager.merge(sid)),
        "The project folder has uncommitted changes; commit or stash them before merging"
    );
    // Commit a clashing change in the project: the merge must stop and change nothing.
    git(project, &["commit", "-q", "-am", "project edit"]);
    let before = git(project, &["rev-parse", "HEAD"]);
    let err = conflict_text(f.manager.merge(sid));
    assert!(
        err.starts_with("Merge stopped with a conflict, nothing was changed: "),
        "{err}"
    );
    assert_eq!(git(project, &["rev-parse", "HEAD"]), before);
    assert_eq!(git(project, &["status", "--porcelain"]), "");
    assert!(wt.exists(), "worktree removed after a failed merge");
    assert_eq!(f.status(sid), "idle");
    git(project, &["checkout", "-q", "--detach"]);
    assert_eq!(
        conflict_text(f.manager.merge(sid)),
        "The project has no checked-out branch to merge into"
    );
}

/// Go: `TestDiscardNeedsConfirmationAndRemovesWorktreeAndBranch`.
#[test]
fn discard_needs_confirmation_and_removes_worktree_and_branch() {
    let Some(f) = Review::new("discard_needs_confirmation_and_removes_worktree_and_branch") else {
        return;
    };
    let session = f.isolated();
    let (sid, wt) = (&session.id, worktree(&session));
    let branch = branch(&session);
    write_file(&wt.join("scratch.txt"), "throw away\n");
    for confirm in [
        Value::Null,
        Value::Bool(false),
        s("true"),
        Value::Number(1.0),
    ] {
        assert_eq!(
            request_text(f.manager.discard(sid, &confirm)),
            "Discarding deletes the session's work; repeat with confirm=true"
        );
    }
    assert!(wt.join("scratch.txt").exists());
    f.manager.discard(sid, &Value::Bool(true)).unwrap();
    assert!(!wt.exists(), "worktree still exists");
    assert_eq!(git(&f.project, &["branch", "--list", &branch]), "");
    assert_eq!(f.status(sid), "discarded");
    assert_eq!(
        f.events(sid, "review.discarded")[0].get("message"),
        Some(&s("Session discarded: worktree and branch deleted."))
    );
    conflict_text(f.start(sid, "more"));
}

/// Go: `TestReviewActionsNeedAnIdleIsolatedSession`.
#[test]
fn review_actions_need_an_idle_isolated_session() {
    let Some(f) = Review::new("review_actions_need_an_idle_isolated_session") else {
        return;
    };
    let (plain, null) = (f.plain(), Value::Null);
    let need = "Review actions need an isolated session";
    assert_eq!(request_text(f.manager.commit(&plain.id, &s("msg"))), need);
    let yes = Value::Bool(true);
    assert_eq!(request_text(f.manager.discard(&plain.id, &yes)), need);
    assert_eq!(request_text(f.manager.merge(&plain.id)), need);
    let pr = f.manager.open_pr(&plain.id, &null, &null, &null);
    assert_eq!(request_text(pr), need);
    let session = f.isolated();
    f.start(&session.id, "busy").unwrap();
    let busy = "Wait for the running turn to finish, or stop it first";
    let asked = Instant::now();
    let commit = f.manager.commit(&session.id, &s("msg"));
    assert_eq!(conflict_text(commit), busy);
    assert!(asked.elapsed() < f.manager.settle_limit, "it waited");
    write_file(
        &f.project.join("orchestra.json"),
        r#"{"pipeline": {"verify_command": "git status"}}"#,
    );
    assert_eq!(conflict_text(f.manager.verify(&session.id)), busy);
    f.finish_turn(&session.id);
    fs::remove_dir_all(worktree(&session)).unwrap();
    assert_eq!(
        request_text(f.manager.commit(&session.id, &s("msg"))),
        "The session's worktree folder is missing"
    );
}

/// Go: `TestOpenPRPushesBranchAndCallsGH`.
#[test]
fn open_pr_pushes_branch_and_calls_gh() {
    let Some(f) = Review::new("open_pr_pushes_branch_and_calls_gh") else {
        return;
    };
    let remote = f.dir.path().join("remote.git");
    let url = remote.to_string_lossy().into_owned();
    git(f.dir.path(), &["init", "-q", "--bare", &url]);
    let session = f.isolated();
    let (sid, wt) = (&session.id, worktree(&session));
    write_file(&wt.join("greeting.txt"), "for review\n");
    f.manager.commit(sid, &s("for review")).unwrap();
    let null = Value::Null;
    assert_eq!(
        conflict_text(f.manager.open_pr(sid, &null, &null, &null)),
        "The project has no 'origin' remote to push to"
    );
    git(&f.project, &["remote", "add", "origin", &url]);
    assert_eq!(
        request_text(f.manager.open_pr(sid, &s(" "), &null, &null)),
        "title must contain 1 to 20000 characters"
    );
    assert_eq!(
        request_text(f.manager.open_pr(sid, &null, &s(&"x".repeat(20001)), &null)),
        "body must contain 1 to 20000 characters"
    );
    // The remote is new since the session started, so the user has to agree to it.
    let agreed = s(&url);
    let res = f
        .manager
        .open_pr(sid, &s("Review me"), &null, &agreed)
        .unwrap();
    let link = "https://github.com/example/repo/pull/7";
    assert_eq!(res, Map::from([("url".to_owned(), s(link))]));
    let branch = branch(&session);
    assert_eq!(
        git(&remote, &["rev-parse", &branch]),
        git(&wt, &["rev-parse", "HEAD"])
    );
    let want = [
        "pr",
        "create",
        "--head",
        &branch,
        "--base",
        "main",
        "--title",
        "Review me",
        "--body",
        "Opened from an Agent Orchestra session.",
    ];
    let calls = f.pr.lock().unwrap().clone();
    assert_eq!(calls.len(), 1, "gh ran for a refused request: {calls:?}");
    assert_eq!(calls[0], want);
    assert_eq!(
        f.events(sid, "review.pr")[0].get("message"),
        Some(&s(&format!("Opened pull request {link}")))
    );
    assert_eq!(f.status(sid), "idle");
}

/// Go: `TestReviewStateReportsBranchAheadAndDirty`.
#[test]
fn review_state_reports_branch_ahead_and_dirty() {
    let Some(f) = Review::new("review_state_reports_branch_ahead_and_dirty") else {
        return;
    };
    let session = f.isolated();
    let sid = &session.id;
    write_file(&worktree(&session).join("greeting.txt"), "changed\n");
    let state = |sid: &str, key: &str| {
        let st = f.manager.review_state(sid).unwrap();
        st.get(key).cloned().unwrap()
    };
    assert_eq!(state(sid, "isolated"), Value::Bool(true));
    assert_eq!(state(sid, "branch"), s(&branch(&session)));
    assert_eq!(state(sid, "target_branch"), s("main"));
    assert_eq!(state(sid, "dirty"), Value::Number(1.0));
    assert_eq!(state(sid, "ahead"), Value::Number(0.0));
    assert_eq!(state(sid, "has_remote"), Value::Bool(false));
    assert_eq!(state(sid, "problem"), Value::Null);
    assert_eq!(state(sid, "verify_command"), Value::Null);
    f.manager.commit(sid, &s("c")).unwrap();
    assert_eq!(state(sid, "dirty"), Value::Number(0.0));
    assert_eq!(state(sid, "ahead"), Value::Number(1.0));
    // The configured remote is the one looked for.
    git(&f.project, &["remote", "add", "origin", "nowhere"]);
    assert_eq!(state(sid, "has_remote"), Value::Bool(true));
    write_file(
        &f.project.join("orchestra.json"),
        r#"{"git": {"remote": "upstream"}, "pipeline": {"verify_command": "make"}}"#,
    );
    assert_eq!(state(sid, "has_remote"), Value::Bool(false));
    assert_eq!(state(sid, "verify_command"), s("make"));
    // A session in the project folder, and a closed one, have no git state.
    let plain = f.plain().id;
    assert_eq!(state(&plain, "isolated"), Value::Bool(false));
    assert_eq!(state(&plain, "branch"), Value::Null);
    with_store(&f.store, |st| st.update_session_status(sid, "merged")).unwrap();
    assert_eq!(state(sid, "status"), s("merged"));
    assert_eq!(state(sid, "branch"), Value::Null);
}

/// Writes a shell hook that leaves `marker` behind if git ever runs it.
fn hook_script(path: &Path, marker: &Path) {
    let marker = marker.to_string_lossy().replace('\\', "/");
    write_file(path, &format!("#!/bin/sh\necho ran > '{marker}'\n"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Go: `TestReviewActionsNeverRunHooksTheAgentWrote`.
#[test]
fn review_actions_never_run_hooks_the_agent_wrote() {
    let Some(f) = Review::new("review_actions_never_run_hooks_the_agent_wrote") else {
        return;
    };
    git(&f.project, &["config", "core.hooksPath", ".husky"]); // a Husky-style project
    let session = f.isolated();
    let wt = worktree(&session);
    let marker = f.dir.path().join("hook-ran");
    for hook in ["pre-commit", "post-commit", "post-merge"] {
        hook_script(&wt.join(".husky").join(hook), &marker);
    }
    write_file(&wt.join("greeting.txt"), "hooked\n");
    f.manager.commit(&session.id, &s("agent work")).unwrap();
    assert!(
        !marker.exists(),
        "a hook written by the agent ran on commit"
    );
    f.manager.merge(&session.id).unwrap();
    assert!(!marker.exists(), "a hook written by the agent ran on merge");
}

/// Go: `TestForgedGitLinkInWorktreeIsRefused`.
#[test]
fn forged_git_link_in_worktree_is_refused() {
    let Some(f) = Review::new("forged_git_link_in_worktree_is_refused") else {
        return;
    };
    let session = f.isolated();
    let (sid, wt) = (&session.id, worktree(&session));
    let marker = f.dir.path().join("filter-ran");
    // A complete repository the agent controls, with a clean filter that leaves a marker.
    let evil = wt.join("evil");
    git(f.dir.path(), &["init", "-q", &evil.to_string_lossy()]);
    let filter = format!(
        "sh -c 'echo ran > \"{}\"; cat'",
        marker.to_string_lossy().replace('\\', "/")
    );
    git(&evil, &["config", "filter.x.clean", &filter]);
    write_file(&wt.join(".gitattributes"), "*.txt filter=x\n");
    write_file(&wt.join(".git"), "gitdir: evil/.git\n");
    write_file(&wt.join("greeting.txt"), "changed\n");
    git(&wt, &["add", "greeting.txt"]);
    assert!(marker.exists(), "test setup: the forged filter did not run");
    fs::remove_file(&marker).unwrap();
    let null = Value::Null;
    assert_eq!(conflict_text(f.manager.commit(sid, &s("x"))), FORGED_LINK);
    assert_eq!(conflict_text(f.manager.merge(sid)), FORGED_LINK);
    let pr = f.manager.open_pr(sid, &null, &null, &null);
    assert_eq!(conflict_text(pr), FORGED_LINK);
    // Reading the state must stay possible, without using the forged repository.
    let st = f.manager.review_state(sid).unwrap();
    assert_eq!(st.get("problem"), Some(&s(FORGED_LINK)));
    assert_eq!(st.get("branch"), Some(&Value::Null));
    assert!(!marker.exists(), "a filter from the forged repository ran");
    assert!(!writer(&wt).is_locked(), "a refused action kept the lock");
}

/// Go: `TestMergeRefusesAWorktreeSwitchedToAnotherBranch`.
#[test]
fn merge_refuses_a_worktree_switched_to_another_branch() {
    let Some(f) = Review::new("merge_refuses_a_worktree_switched_to_another_branch") else {
        return;
    };
    let session = f.isolated();
    let (sid, wt) = (&session.id, worktree(&session));
    let own = branch(&session);
    git(&wt, &["checkout", "-q", "-b", "not-orchestra"]);
    write_file(&wt.join("greeting.txt"), "elsewhere\n");
    git(&wt, &["commit", "-q", "-am", "x"]);
    let want = format!(
        "The session worktree is no longer on its branch {own}; switch it back or discard the session"
    );
    assert_eq!(conflict_text(f.manager.merge(sid)), want);
    // Go's state names the branch the session should be on, next to the problem.
    let st = f.manager.review_state(sid).unwrap();
    assert_eq!(st.get("branch"), Some(&s(&own)));
    assert_eq!(st.get("problem"), Some(&s(&want)));
    assert_eq!(st.get("dirty"), Some(&Value::Null));
    // Discard still works and must not delete the foreign branch.
    f.manager.discard(sid, &Value::Bool(true)).unwrap();
    assert_ne!(git(&f.project, &["branch", "--list", "not-orchestra"]), "");
    assert_eq!(git(&f.project, &["branch", "--list", &own]), "");
}

/// Go: `TestCommitRefusesANestedRepositoryTheAgentCreated`.
#[test]
fn commit_refuses_a_nested_repository_the_agent_created() {
    let Some(f) = Review::new("commit_refuses_a_nested_repository_the_agent_created") else {
        return;
    };
    let session = f.isolated();
    let wt = worktree(&session);
    let sub = wt.join("sub");
    git(f.dir.path(), &["init", "-q", &sub.to_string_lossy()]);
    write_file(&sub.join("x.txt"), "x\n");
    git(&sub, &["add", "."]);
    git(&sub, &["commit", "-q", "-m", "nested"]);
    assert_eq!(
        conflict_text(f.manager.commit(&session.id, &s("with nested repo"))),
        "The session contains a nested git repository (sub); delete its .git folder, or move it out of the session, before committing"
    );
    assert_eq!(git(&wt, &["log", "-1", "--format=%s"]), "first");
    assert_eq!(git(&wt, &["diff", "--cached", "--name-only"]), "");
}

/// Go: `TestDiscardStillWorksAfterTheGitLinkWasForged`.
#[test]
fn discard_still_works_after_the_git_link_was_forged() {
    let Some(f) = Review::new("discard_still_works_after_the_git_link_was_forged") else {
        return;
    };
    let session = f.isolated();
    let wt = worktree(&session);
    write_file(&wt.join(".git"), "gitdir: somewhere-else\n");
    assert_eq!(
        conflict_text(f.manager.commit(&session.id, &s("x"))),
        FORGED_LINK
    );
    f.manager.discard(&session.id, &Value::Bool(true)).unwrap();
    assert!(!wt.exists(), "worktree still exists");
    assert_eq!(f.status(&session.id), "discarded");
}

/// Makes `link` a link to the folder `target` (a junction on Windows).
fn link_dir(target: &Path, link: &Path) {
    #[cfg(windows)]
    {
        let out = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .args([link, target])
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J: {out:?}");
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// Go: `TestReviewHoldsResolveALinkedDataFolder`: review actions and turns must block
/// each other even when the data folder is a link and the writer lease is gone.
#[test]
fn review_holds_resolve_a_linked_data_folder() {
    let Some(mut f) = Review::new("review_holds_resolve_a_linked_data_folder") else {
        return;
    };
    let (target, link) = (f.dir.path().join("real-data"), f.dir.path().join("linked"));
    fs::create_dir(&target).unwrap();
    link_dir(&target, &link);
    f.restart_in(link);
    let path = s(&f.project.to_string_lossy());
    f.pid = with_store(&f.store, |st| st.add_project(&path)).unwrap().id;

    let blocked = f.isolated();
    with_store(&f.store, |st| {
        st.update_session_status(&blocked.id, "cleanup_failed")
    })
    .unwrap();
    let wt = blocked.worktree.clone().unwrap();
    conflict_text(f.manager.hold(&blocked.id, 60, &[&wt]));

    let held = f.isolated();
    let wt = held.worktree.clone().unwrap();
    let hold = f.manager.hold(&held.id, 60, &[&wt]).unwrap();
    writer(Path::new(&wt)).release("", true).unwrap(); // only the hold is left
    assert_eq!(
        conflict_text(f.start(&held.id, "during a review action")),
        "A review action (commit, merge, verify...) is running in this folder"
    );
    assert_eq!(
        conflict_text(f.manager.hold(&held.id, 60, &[&wt])),
        "Another review action is already running in this session"
    );
    drop(hold);
    f.start(&held.id, "after the action").unwrap();
    f.finish_turn(&held.id);
}

/// Go's `holdFolders` and `folderHold`: the lease is the action's, a second folder that
/// is refused gives the first one back, and only a released hold frees the folders.
#[test]
fn holds_take_and_return_the_writer_locks() {
    let Some(f) = Review::new("holds_take_and_return_the_writer_locks") else {
        return;
    };
    let session = f.isolated();
    let (sid, wt) = (&session.id, worktree(&session));
    let texts = [&wt, &f.project].map(|p| p.to_string_lossy().into_owned());
    let folders = [texts[0].as_str(), texts[1].as_str()];
    {
        let _hold = f.manager.hold(sid, 60, &folders).unwrap();
        for folder in [&wt, &f.project] {
            let current = writer(folder).current_lock().unwrap();
            assert_eq!(current.get("task_id"), Some(&s(sid)));
            let owner = format!("review-{sid}-{}", f.manager.launch);
            assert_eq!(current.get("agent_id"), Some(&s(&owner)));
        }
    }
    assert!(!writer(&wt).is_locked() && !writer(&f.project).is_locked());

    let other = writer(&f.project);
    assert!(other.acquire("t", "other", "x", 60, false).unwrap());
    assert_eq!(
        conflict_text(f.manager.hold(sid, 60, &folders)),
        "The folder's writer lock is held by another agent"
    );
    assert!(!writer(&wt).is_locked(), "the first folder stayed locked");
    assert!(!f.manager.holding(sid));
    other.release("other", false).unwrap();

    assert_eq!(
        request_text(f.manager.hold(sid, 60, &[folders[0], "no-such-folder"])),
        "The session or project folder is missing or inaccessible"
    );
    f.manager.hold(sid, 60, &folders).unwrap().keep_locked();
    assert!(writer(&wt).is_locked() && writer(&f.project).is_locked());
    assert!(!f.manager.holding(sid));
    f.manager.close();
    assert_eq!(
        conflict_text(f.manager.hold(sid, 60, &folders)),
        "Session manager is shutting down"
    );
}

/// A lease that can't be extended is logged but still ends the hold (Go: `keepLocked`).
#[test]
fn keeping_a_lost_lease_still_ends_the_hold() {
    let Some(f) = Review::new("keeping_a_lost_lease_still_ends_the_hold") else {
        return;
    };
    let session = f.isolated();
    let wt = session.worktree.clone().unwrap();
    let hold = f.manager.hold(&session.id, 60, &[&wt]).unwrap();
    writer(Path::new(&wt)).release("", true).unwrap();
    hold.keep_locked();
    assert!(!f.manager.holding(&session.id));
}

/// Go's nested-repository check reads the raw diff by words.
#[test]
fn nested_repositories_are_found_in_the_raw_diff() {
    let zero = "0".repeat(40);
    let raw = format!(
        ":000000 160000 {zero} {zero} A\tsub\n\
         :100644 100644 {zero} {zero} M\t160000\n\
         :160000 100644 {zero} {zero} T\twas sub\n"
    );
    assert_eq!(nested_repositories(&raw), ["sub", "sub"]);
    assert!(nested_repositories("").is_empty());
}

/// Starts a turn that changes a file, and returns once its end was announced. The agent is
/// then still cleaning up, until the channel gets a message.
pub(in crate::app::manager) fn announced_turn(f: &Review) -> (Session, mpsc::Sender<()>) {
    let session = f.isolated();
    let file = worktree(&session).join("greeting.txt");
    f.on_send(&session.id, move || write_file(&file, "changed\n"));
    let cleaned = f.player(&session.id).hold_cleanup();
    f.start(&session.id, "go").unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while f.events(&session.id, TURN_COMPLETED).is_empty() {
        assert!(Instant::now() < until, "the turn did not end");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(f.manager.busy(&session.id), "the turn is already over");
    (session, cleaned)
}

/// Go: `TestACommitRightAfterTheEndOfATurnWaitsForIt`. The page lets the user commit as soon as it is
/// told that the turn ended, which is a moment before the server is done with it.
#[test]
fn a_commit_right_after_the_end_of_a_turn_waits_for_it() {
    let Some(f) = Review::new("a_commit_right_after_the_end") else {
        return;
    };
    let (session, cleaned) = announced_turn(&f);
    let agent = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        cleaned.send(()).unwrap();
    });
    f.manager.commit(&session.id, &s("right away")).unwrap();
    agent.join().unwrap();
    let subject = git(&worktree(&session), &["log", "-1", "--format=%s"]);
    assert_eq!(subject, "right away");
}

/// Go: `TestACommitDoesNotWaitForEver`. An agent that takes too long to stop is reported as before.
#[test]
fn a_commit_does_not_wait_for_ever() {
    let short = |m: &mut Manager| m.settle_limit = Duration::from_millis(20);
    let Some(f) = Review::with("a_commit_does_not_wait_for_ever", short) else {
        return;
    };
    let (session, cleaned) = announced_turn(&f);
    assert_eq!(
        conflict_text(f.manager.commit(&session.id, &s("too early"))),
        "Wait for the running turn to finish, or stop it first"
    );
    cleaned.send(()).unwrap();
    f.finish_turn(&session.id);
}
