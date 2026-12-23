//! S01 (migration review): a finished handoff publishes only the work it handed off.
//! Each test names the Go test in `internal/daemon` (`handoff_test.go`) it matches.

use super::gitsync_tests::{Remote, first_error, new_remote_repo, sync_failures};
use super::*;

/// The helper test that passes, but changes the work tree while verifying, as a leftover
/// process could (Go's `verify-edits` mode).
const EDITS: &str = "daemon::tests::handoff_tests::helper_verify_edits";

/// Go: `TestMain`, mode `verify-edits`. Does nothing in a normal test run.
#[test]
fn helper_verify_edits() {
    if playing(EDITS) {
        let written = std::fs::write("sneaky.py", "x = 1\n");
        std::process::exit(i32::from(written.is_err()));
    }
}

/// Go: `skipReasons`.
pub(super) fn skip_reasons(d: &Daemon) -> Vec<String> {
    events_of(d, EventType::CustomEvent)
        .into_iter()
        .filter(|e| e.payload.get("action") == Some(&text("handoff_skipped")))
        .map(|e| match e.payload.get("reason") {
            Some(Value::String(reason)) => reason.clone(),
            other => panic!("reason {other:?}"),
        })
        .collect()
}

/// Go: `nothingPublished`. HEAD and the remote still point at the base commit, and no
/// commit or sync was reported.
fn assert_nothing_published(r: &Remote, d: &Daemon) {
    assert_eq!(r.f.head(), r.f.base_sha, "committed");
    assert_eq!(r.origin_sha("main"), r.f.base_sha, "main was pushed");
    assert_eq!(r.origin_sha("go-backend"), r.f.base_sha, "synced");
    assert!(events_of(d, EventType::GitSynced).is_empty());
    assert!(events_of(d, EventType::GitCommitted).is_empty());
}

/// Another agent claims, edits and pauses.
fn later_writer(r: &Remote, d: &mut Daemon) {
    assert!(claim(&d.locks, &d.bus, "TASK-2", "codex", "", 1800, false).unwrap());
    std::fs::write(r.f.repo.join("half_done.py"), "def half(): ...\n").unwrap();
    let git = Some(&mut d.git);
    let res = release(&d.locks, &d.bus, "codex", "paused", "", false, git).unwrap();
    assert!(res.released && !res.no_snapshot, "{res:?}");
}

/// The payload of the newest handoff.
fn last_handoff(d: &Daemon) -> Map {
    events_of(d, EventType::HandoffRequest)
        .pop()
        .unwrap()
        .payload
}

/// Go: `TestCompleteHandoffDoesNotPublishALaterWritersWork` and
/// `TestLaterWritersHandoffIsSkippedAsTreeChanged`.
#[test]
fn complete_handoff_does_not_publish_a_later_writers_work() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    r.f.agent_finishes(&d, "complete");
    later_writer(&r, &mut d);
    tick(&mut d);
    assert_nothing_published(&r, &d);
    assert_eq!(skip_reasons(&d), ["tree_changed", "policy"]);
    assert!(
        events_of(&d, EventType::VerificationStarted).is_empty(),
        "verification ran for a superseded handoff"
    );
    assert!(!d.locks.is_locked(), "the daemon kept the lock");
}

/// Go: `TestEditWithoutAClaimAfterACompleteHandoffIsNotPublished`.
#[test]
fn edit_without_a_claim_after_a_complete_handoff_is_not_published() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    r.f.agent_finishes(&d, "complete");
    std::fs::write(
        r.f.repo.join("feature.py"),
        "def feature(): return 'changed'\n",
    )
    .unwrap();
    tick(&mut d);
    assert_nothing_published(&r, &d);
    assert_eq!(skip_reasons(&d), ["tree_changed"]);
}

/// Go: `TestCommitAfterACompleteHandoffIsNotPublished`. The same files at another HEAD.
#[test]
fn commit_after_a_complete_handoff_is_not_published() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    r.f.agent_finishes(&d, "complete");
    git(&r.f.repo, &["commit", "-q", "--allow-empty", "-m", "later"]);
    let later = r.f.head();
    tick(&mut d);
    assert_eq!(r.f.head(), later);
    assert_eq!(r.origin_sha("main"), r.f.base_sha);
    assert_eq!(skip_reasons(&d), ["tree_changed"]);
}

/// Go: `TestTreeChangedDuringVerificationIsNotPublished` and
/// `TestChangeDuringVerificationNamesTheFiles`. The owner's rule: verification must not
/// change files that would be committed, and the failure names them.
#[test]
fn tree_changed_during_verification_is_not_published() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    d.config.pipeline.verify_command = Some(verify_command(EDITS));
    r.f.agent_finishes(&d, "complete");
    tick(&mut d);
    assert_nothing_published(&r, &d);
    assert_eq!(sync_failures(&d), ["tree"]);
    assert_eq!(
        first_error(&d),
        "the work tree changed after the handoff: sneaky.py"
    );
    assert_eq!(d.state, State::Error);
}

/// No Go test: verification that commits leaves a clean tree with the same files, so only
/// the check right after it can see that HEAD moved.
#[test]
fn commit_during_verification_is_not_published() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    d.config.pipeline.verify_command =
        Some("git add . && git commit -q -m \"made while verifying\"".to_owned());
    r.f.agent_finishes(&d, "complete");
    tick(&mut d);
    assert_ne!(r.f.head(), r.f.base_sha, "verification didn't commit");
    assert_eq!(r.origin_sha("main"), r.f.base_sha, "main was pushed");
    assert_eq!(sync_failures(&d), ["tree"]);
    assert_eq!(
        first_error(&d),
        "the work tree changed after the handoff: HEAD moved"
    );
    assert!(events_of(&d, EventType::GitSynced).is_empty());
}

/// Go: `TestHandoffWithoutASnapshotIsNotPublishedInAGitWorkspace`. What an older program
/// (or a hand-written event) sends.
#[test]
fn handoff_without_a_snapshot_is_not_published_in_a_git_workspace() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    std::fs::write(r.f.repo.join("feature.py"), "x\n").unwrap();
    assert!(claim(&d.locks, &d.bus, "TASK-1", "claude", "", 1800, false).unwrap());
    release(&d.locks, &d.bus, "claude", "complete", "", false, None).unwrap();
    tick(&mut d);
    assert_nothing_published(&r, &d);
    assert_eq!(skip_reasons(&d), ["tree_unknown"]);
}

/// No Go test: a work tree that can't be read when the daemon looks at it.
#[test]
fn unreadable_tree_is_not_published() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    r.f.agent_finishes(&d, "complete");
    std::fs::write(r.f.repo.join(".git").join("index"), "not an index").unwrap();
    tick(&mut d);
    assert_nothing_published(&r, &d);
    assert_eq!(skip_reasons(&d), ["tree_unreadable"]);
}

/// Go: `TestReleaseRecordsTheHandedOffTree`.
#[test]
fn release_records_the_handed_off_tree() {
    let _serial = serial();
    let f = new_repo();
    let d = f.daemon(LOCK_HELD);
    f.agent_finishes(&d, "complete");
    // The tree `git add .` stages, read without touching the real index.
    assert_eq!(git(&f.repo, &["diff", "--cached", "--name-only"]), "");
    git(&f.repo, &["add", "."]);
    let want = Map::from([
        ("head".to_owned(), text(&f.base_sha)),
        ("tree".to_owned(), text(&git(&f.repo, &["write-tree"]))),
    ]);
    assert_eq!(last_handoff(&d).get("snapshot"), Some(&Value::Object(want)));
}

/// Go: `TestReleaseOutsideAGitWorkspaceRecordsNoSnapshot`.
#[test]
fn release_outside_a_git_workspace_records_no_snapshot() {
    let _serial = serial();
    let tmp = TempDir::new();
    let mut d = Daemon::new(Config {
        workspace_root: tmp.0.to_str().unwrap().to_owned(),
        ..Config::default()
    })
    .unwrap();
    assert!(claim(&d.locks, &d.bus, "TASK-1", "claude", "", 1800, false).unwrap());
    let git = Some(&mut d.git);
    let res = release(&d.locks, &d.bus, "claude", "complete", "", false, git).unwrap();
    assert!(!res.no_snapshot);
    assert!(!last_handoff(&d).contains_key("snapshot"));
}

/// Go: `TestHandoffShipsWhenTheRuntimeFolderIsNotIgnored`. The events and lock the daemon
/// writes after the release are not part of the handed-off tree, nor committed.
#[test]
fn handoff_ships_when_the_runtime_folder_is_not_ignored() {
    let _serial = serial();
    let r = new_remote_repo();
    git(&r.f.repo, &["rm", "-q", ".gitignore"]);
    git(&r.f.repo, &["commit", "-q", "-m", "no ignore"]);
    git(
        &r.f.repo,
        &["push", "-q", "origin", "main", "main:go-backend"],
    );
    let mut d = r.pushing_daemon();
    r.f.agent_finishes(&d, "complete");
    tick(&mut d);
    assert!(skip_reasons(&d).is_empty(), "{:?}", skip_reasons(&d));
    assert!(sync_failures(&d).is_empty(), "{:?}", sync_failures(&d));
    assert_eq!(
        git(&r.f.repo, &["ls-tree", "-r", "--name-only", "HEAD"]),
        "feature.py"
    );
    assert_eq!(r.origin_sha("main"), r.f.head());
}

/// No Go test: when only the runtime folder changed, there is nothing to commit, and the
/// sync still succeeds.
#[test]
fn only_runtime_files_changed_commits_nothing() {
    let _serial = serial();
    let r = new_remote_repo();
    git(&r.f.repo, &["rm", "-q", ".gitignore"]);
    git(&r.f.repo, &["commit", "-q", "-m", "no ignore"]);
    let head = r.f.head();
    let mut d = r.pushing_daemon();
    assert!(claim(&d.locks, &d.bus, "TASK-1", "claude", "", 1800, false).unwrap());
    let git = Some(&mut d.git);
    release(&d.locks, &d.bus, "claude", "complete", "", false, git).unwrap();
    tick(&mut d);
    assert!(sync_failures(&d).is_empty(), "{:?}", sync_failures(&d));
    assert!(events_of(&d, EventType::GitCommitted).is_empty());
    assert_eq!(r.f.head(), head);
    assert_eq!(r.origin_sha("main"), head);
}

/// Go: `TestCommitHookThatAddsFilesIsUndone`. A commit hook that stages more files changes
/// what is committed: the commit is undone and nothing is pushed.
#[test]
fn commit_hook_that_adds_files_is_undone() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    let hook = r.f.repo.join(".git").join("hooks").join("pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(
        &hook,
        "#!/bin/sh\necho extra > extra.txt\ngit add extra.txt\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    r.f.agent_finishes(&d, "complete");
    tick(&mut d);
    assert_nothing_published(&r, &d);
    assert_eq!(sync_failures(&d), ["tree"]);
    assert_eq!(
        first_error(&d),
        "the commit changed what was handed off: extra.txt"
    );
}

/// Go: `TestReleaseReportsAMissingSnapshot`.
#[test]
fn release_reports_a_missing_snapshot() {
    let _serial = serial();
    let f = new_repo();
    let mut d = f.daemon(LOCK_HELD);
    assert!(claim(&d.locks, &d.bus, "TASK-1", "claude", "", 1800, false).unwrap());
    std::fs::write(f.repo.join(".git").join("index"), "not an index").unwrap();
    let git = Some(&mut d.git);
    let res = release(&d.locks, &d.bus, "claude", "complete", "", false, git).unwrap();
    assert!(res.released && res.no_snapshot, "{res:?}");
    assert!(!last_handoff(&d).contains_key("snapshot"));
}

/// No Go test: at most 20 changed paths are named.
#[test]
fn a_failure_names_at_most_20_paths() {
    let _serial = serial();
    let f = new_repo();
    let mut d = f.daemon(LOCK_HELD);
    let want = d.git.snapshot().unwrap();
    for n in 10..32 {
        std::fs::write(f.repo.join(format!("f{n}")), "x").unwrap();
    }
    let mut got = d.git.snapshot().unwrap();
    got.head = "other".to_owned();
    let names: Vec<String> = (10..30).map(|n| format!("f{n}")).collect();
    assert_eq!(
        d.tree_changed("changed", &got, &want),
        format!("changed: HEAD moved; {}, and 2 more", names.join(", "))
    );
}
