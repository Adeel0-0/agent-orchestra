//! Pipeline runs that push to a real bare origin. Each test names the Go test in
//! `internal/daemon` (`gitsync_test.go`, `gitnames_test.go`) it matches.

use super::*;

/// Go: `remoteFixture`.
pub(super) struct Remote {
    pub(super) f: Repo,
    _tmp: TempDir,
    pub(super) origin: PathBuf,
}

/// Go: `newRemoteRepo`.
pub(super) fn new_remote_repo() -> Remote {
    let f = new_repo();
    let tmp = TempDir::new();
    let origin = tmp.0.join("origin.git");
    let origin_text = origin.to_str().unwrap();
    git(
        &f.repo,
        &["init", "-q", "--bare", "-b", "main", origin_text],
    );
    git(&f.repo, &["remote", "add", "origin", origin_text]);
    git(
        &f.repo,
        &["push", "-q", "origin", "main", "main:go-backend"],
    );
    Remote {
        f,
        _tmp: tmp,
        origin,
    }
}

impl Remote {
    /// Go: `pushingDaemon`.
    pub(super) fn pushing_daemon(&self) -> Daemon {
        let mut d = self.f.daemon(LOCK_HELD);
        d.config.git.auto_push = true;
        d.config.git.sync_branches = vec!["go-backend".to_owned()];
        d
    }

    /// Go: `originSHA`.
    pub(super) fn origin_sha(&self, branch: &str) -> String {
        git(&self.origin, &["rev-parse", branch])
    }
}

/// Go: `syncFailures`.
pub(super) fn sync_failures(d: &Daemon) -> Vec<String> {
    events_of(d, EventType::GitSyncFailed)
        .into_iter()
        .map(|e| match e.payload.get("step") {
            Some(Value::String(step)) => step.clone(),
            other => panic!("step {other:?}"),
        })
        .collect()
}

pub(super) fn first_error(d: &Daemon) -> String {
    match events_of(d, EventType::GitSyncFailed)[0]
        .payload
        .get("error")
    {
        Some(Value::String(text)) => text.clone(),
        other => panic!("error {other:?}"),
    }
}

/// Go: `TestSuccessfulHandoffPushesMainAndFastForwardsSyncBranch`.
#[test]
fn successful_handoff_pushes_main_and_fast_forwards_sync_branch() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    r.f.agent_finishes(&d, "complete");
    tick(&mut d);

    let head = r.f.head();
    assert_ne!(head, r.f.base_sha);
    assert_eq!(r.origin_sha("main"), head);
    assert_eq!(r.origin_sha("go-backend"), head);
    assert_eq!(
        git(&r.f.repo, &["branch", "--show-current"]),
        "main",
        "a checkout happened"
    );
    assert!(sync_failures(&d).is_empty(), "{:?}", sync_failures(&d));
    let synced = events_of(&d, EventType::GitSynced);
    assert_eq!(synced.len(), 1);
    assert_eq!(
        synced[0].payload,
        Map::from([
            ("main_branch".to_owned(), text("main")),
            (
                "synced_branches".to_owned(),
                Value::Array(vec![text("go-backend")])
            ),
            ("pushed".to_owned(), Value::Bool(true)),
        ])
    );
    assert_eq!(d.state, State::IdleClean);
}

/// Go: `TestRebaseConflictIsAbortedAndNothingIsPushed`.
#[test]
fn rebase_conflict_is_aborted_and_nothing_is_pushed() {
    let _serial = serial();
    let r = new_remote_repo();
    // Someone else pushes a conflicting feature.py to origin first.
    let tmp = TempDir::new();
    let other = tmp.0.join("other");
    git(
        &r.f.repo,
        &[
            "clone",
            "-q",
            r.origin.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    git(&other, &["config", "user.email", "other@example.com"]);
    git(&other, &["config", "user.name", "other"]);
    std::fs::write(other.join("feature.py"), "def feature(): return 'theirs'\n").unwrap();
    git(&other, &["add", "."]);
    git(&other, &["commit", "-q", "-m", "theirs"]);
    git(&other, &["push", "-q", "origin", "main"]);
    let theirs = r.origin_sha("main");

    let mut d = r.pushing_daemon();
    r.f.agent_finishes(&d, "complete");
    tick(&mut d);

    assert_eq!(sync_failures(&d), ["rebase"]);
    assert_eq!(d.state, State::Error);
    assert_eq!(
        r.origin_sha("main"),
        theirs,
        "origin changed after a failed rebase"
    );
    assert_eq!(r.origin_sha("go-backend"), r.f.base_sha);
    for dir in ["rebase-merge", "rebase-apply"] {
        assert!(
            !r.f.repo.join(".git").join(dir).exists(),
            ".git/{dir} left behind: rebase was not aborted"
        );
    }
    assert_eq!(
        git(&r.f.repo, &["status", "--porcelain"]),
        "",
        "tree not clean after abort"
    );
    let err = first_error(&d);
    assert!(
        !err.is_empty() && err.len() <= 2000 * 4,
        "error text {err:?}"
    );
    assert!(events_of(&d, EventType::GitSynced).is_empty());
}

/// Go: `TestWrongBranchCheckedOutCommitsNothing`.
#[test]
fn wrong_branch_checked_out_commits_nothing() {
    let _serial = serial();
    let r = new_remote_repo();
    git(&r.f.repo, &["switch", "-q", "-c", "experiment"]);
    let mut d = r.pushing_daemon();
    r.f.agent_finishes(&d, "complete");
    tick(&mut d);

    assert_eq!(sync_failures(&d), ["branch"]);
    assert_eq!(first_error(&d), "checked out 'experiment', expected 'main'");
    assert_eq!(r.f.head(), r.f.base_sha);
    assert_eq!(r.origin_sha("main"), r.f.base_sha);
    assert_eq!(d.state, State::Error);
}

/// Go: `TestPostSyncCommandIsSkippedAfterASyncFailure`.
#[test]
fn post_sync_command_is_skipped_after_a_sync_failure() {
    let _serial = serial();
    let r = new_remote_repo();
    git(&r.f.repo, &["switch", "-q", "-c", "experiment"]);
    let mut d = r.pushing_daemon();
    let tmp = TempDir::new();
    let marker = tmp.0.join("post.txt");
    d.config.pipeline.post_sync_command = Some(format!("echo ran>\"{}\"", marker.display()));
    r.f.agent_finishes(&d, "complete");
    tick(&mut d);
    assert!(
        !marker.exists(),
        "post_sync_command ran after a failed sync"
    );
}

/// No Go test: the post-sync command runs after a successful sync (the other half of
/// `TestPostSyncCommandIsSkippedAfterASyncFailure`).
#[test]
fn post_sync_command_runs_after_a_successful_sync() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    let tmp = TempDir::new();
    let marker = tmp.0.join("post.txt");
    d.config.pipeline.post_sync_command = Some(format!("echo ran>\"{}\"", marker.display()));
    r.f.agent_finishes(&d, "complete");
    tick(&mut d);
    assert!(marker.exists(), "post_sync_command did not run");
}

/// Go: `TestGitNameThatGitWouldMisreadCommitsNothing` (3 cases). A remote or branch name
/// git would read as an option or a force/delete refspec stops the sync before anything
/// is staged or committed.
#[test]
fn git_name_that_git_would_misread_commits_nothing() {
    let _serial = serial();
    type Configure = fn(&mut Daemon);
    let cases: [(&str, Configure, &str); 3] = [
        (
            "remote --upload-pack",
            |d| d.config.git.remote = "--upload-pack=mk".to_owned(),
            "refusing remote name \"--upload-pack=mk\": it starts with \"-\", so git would read it as an option",
        ),
        (
            "sync branch +force",
            |d| d.config.git.sync_branches = vec!["+go-backend".to_owned()],
            "refusing branch name \"+go-backend\": it starts with \"+\", so git would read it as a force-push refspec",
        ),
        (
            "sync branch empty",
            |d| d.config.git.sync_branches = vec![String::new()],
            "refusing branch name \"\": it is empty",
        ),
    ];
    for (name, configure, want) in cases {
        let r = new_remote_repo();
        let mut d = r.pushing_daemon();
        configure(&mut d);
        r.f.agent_finishes(&d, "complete");
        tick(&mut d);

        assert_eq!(sync_failures(&d), ["config"], "{name}");
        let err = first_error(&d);
        assert!(err.starts_with("refusing "), "{name}: error {err:?}");
        assert_eq!(err, want, "{name}");
        assert_eq!(r.f.head(), r.f.base_sha, "{name}: committed");
        assert_eq!(r.origin_sha("main"), r.f.base_sha, "{name}: pushed");
        assert_eq!(d.state, State::Error, "{name}");
        assert!(
            events_of(&d, EventType::GitCommitted).is_empty(),
            "{name}: GIT_COMMITTED emitted"
        );
    }
}

/// No Go test: with `auto_push` off, the names aren't checked (Go checks them only when
/// pushing), so a bad remote doesn't stop a local commit.
#[test]
fn names_are_not_checked_without_auto_push() {
    let _serial = serial();
    let f = new_repo();
    let mut d = f.daemon(LOCK_HELD);
    d.config.git.remote = "--upload-pack=mk".to_owned();
    f.agent_finishes(&d, "complete");
    tick(&mut d);
    assert!(sync_failures(&d).is_empty());
    assert_ne!(f.head(), f.base_sha);
    assert_eq!(d.state, State::IdleClean);
}
