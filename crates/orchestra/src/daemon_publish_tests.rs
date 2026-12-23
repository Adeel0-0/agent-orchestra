//! The daemon publishes exactly the commit it made from a handoff, never "whatever main is
//! now": someone who ignores the writer lock can commit at any moment. Each test names the Go
//! test in `internal/daemon` (`publish_test.go`) it matches, and makes that commit at one
//! step of the sync, from a hook or filter that git runs there.

use super::gitsync_tests::{Remote, first_error, new_remote_repo, sync_failures};
use super::handoff_tests::skip_reasons;
use super::*;

/// Git's own variables, which a hook inherits and must not use for another repository.
const UNSET: &str = "unset GIT_DIR GIT_INDEX_FILE GIT_WORK_TREE GIT_PREFIX GIT_QUARANTINE_PATH GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES\n";
/// A hook that moves main to an empty commit on top of HEAD.
const EMPTY_COMMIT: &str = "#!/bin/sh\nc=$(git commit-tree -p HEAD -m unclaimed 'HEAD^{tree}') && git update-ref HEAD \"$c\"\n";

fn slashed(path: &Path) -> String {
    path.to_str().unwrap().replace('\\', "/")
}

/// Go: `writeScript`.
pub(super) fn write_script(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn hook(repo: &Path, name: &str) -> PathBuf {
    repo.join(".git").join("hooks").join(name)
}

/// A script that commits a file on main once, as someone ignoring the lock would (Go:
/// `sneak`).
fn sneak(r: &Remote) -> String {
    let repo = slashed(&r.f.repo);
    format!(
        "#!/bin/sh\n{UNSET}cd '{repo}' || exit 1\nif [ ! -e .git/sneaked ]; then\n  : > .git/sneaked\n  echo x > unclaimed.txt\n  git add unclaimed.txt && git commit -q -m unclaimed\nfi\n"
    )
}

/// Fails if the other writer's commit left this computer, or was lost (Go:
/// `unclaimedStaysHere`).
fn assert_unclaimed_stays_here(r: &Remote) {
    for name in ["main", "go-backend"] {
        let files = git(&r.origin, &["ls-tree", "-r", "--name-only", name]);
        assert!(!files.contains("unclaimed.txt"), "origin {name}: {files}");
    }
    let subjects = git(&r.f.repo, &["log", "--format=%s", "main"]);
    assert!(subjects.contains("unclaimed"), "lost: {subjects}");
}

/// Pushes someone else's commit to origin and returns it (Go: `theirsOnOrigin`).
fn theirs_on_origin(r: &Remote) -> String {
    let tmp = TempDir::new();
    let other = tmp.0.join("other");
    let origin = r.origin.to_str().unwrap();
    git(&r.f.repo, &["clone", "-q", origin, other.to_str().unwrap()]);
    git(&other, &["config", "user.email", "other@example.com"]);
    git(&other, &["config", "user.name", "other"]);
    std::fs::write(other.join("theirs.txt"), "theirs\n").unwrap();
    git(&other, &["add", "."]);
    git(&other, &["commit", "-q", "-m", "theirs"]);
    git(&other, &["push", "-q", "origin", "main"]);
    r.origin_sha("main")
}

/// Makes git run `script` when it reads (`clean`) or writes (`smudge`) a file by that name
/// (Go: `filter`). The folder must outlive the test's git commands.
fn filter(r: &Remote, dir: &TempDir, name: &str, kind: &str, script: &str) {
    let path = dir.0.join(kind);
    write_script(&path, &format!("#!/bin/sh\n{script}exec cat\n"));
    let info = r.f.repo.join(".git").join("info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("attributes"), format!("{name} filter=race\n")).unwrap();
    let command = format!("'{}'", slashed(&path));
    git(
        &r.f.repo,
        &["config", &format!("filter.race.{kind}"), &command],
    );
}

fn finish(r: &Remote, d: &mut Daemon) {
    r.f.agent_finishes(d, "complete");
    tick(d);
}

/// Go: `TestCommitMadeDuringTheFetchIsNotPublished`.
#[test]
fn commit_made_during_the_fetch_is_not_published() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    // git runs this in place of the remote's upload-pack, so it runs during the fetch.
    let tmp = TempDir::new();
    let script = tmp.0.join("upload-pack");
    write_script(
        &script,
        &format!("{}exec git-upload-pack \"$@\"\n", sneak(&r)),
    );
    let command = format!("'{}'", slashed(&script));
    git(&r.f.repo, &["config", "remote.origin.uploadpack", &command]);
    finish(&r, &mut d);
    assert_unclaimed_stays_here(&r);
    // The handed-off work itself is fine, and is published.
    assert!(sync_failures(&d).is_empty(), "{:?}", sync_failures(&d));
    let want = git(&r.f.repo, &["rev-parse", "main~1"]);
    assert_eq!(r.origin_sha("main"), want);
    assert_eq!(r.origin_sha("go-backend"), want);
}

/// Go: `TestCommitMadeBetweenThePushesIsNotPublished`.
#[test]
fn commit_made_between_the_pushes_is_not_published() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    write_script(&r.origin.join("hooks").join("post-receive"), &sneak(&r));
    finish(&r, &mut d);
    assert_unclaimed_stays_here(&r);
    assert_ne!(r.origin_sha("main"), r.f.base_sha);
    assert_eq!(r.origin_sha("go-backend"), r.origin_sha("main"));
}

/// Go: `TestCommitMadeJustBeforeTheDaemonsIsNotPublished`. It leaves the right files on the
/// wrong parent.
#[test]
fn commit_made_just_before_the_daemons_is_not_published() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    write_script(&hook(&r.f.repo, "pre-commit"), EMPTY_COMMIT);
    finish(&r, &mut d);
    assert_eq!(r.origin_sha("main"), r.f.base_sha);
    assert_eq!(r.origin_sha("go-backend"), r.f.base_sha);
    // Git may notice the move itself ("commit"); otherwise the daemon does ("tree").
    let fails = sync_failures(&d);
    assert!(fails == ["tree"] || fails == ["commit"], "{fails:?}");
}

/// Go: `TestCommitMadeJustAfterTheDaemonsIsNotPublished`.
#[test]
fn commit_made_just_after_the_daemons_is_not_published() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    write_script(&hook(&r.f.repo, "post-commit"), EMPTY_COMMIT);
    finish(&r, &mut d);
    assert_eq!(r.origin_sha("main"), r.f.base_sha);
    assert_eq!(sync_failures(&d), ["tree"]);
    assert_eq!(
        first_error(&d),
        "HEAD moved while the daemon committed; nothing was published"
    );
}

/// Go: `TestHandoffIsRebasedOntoTheRemotesNewCommits`.
#[test]
fn handoff_is_rebased_onto_the_remotes_new_commits() {
    let _serial = serial();
    let r = new_remote_repo();
    let theirs = theirs_on_origin(&r);
    let mut d = r.pushing_daemon();
    // Another worktree whose folder is away for now, as on an unplugged drive.
    let tmp = TempDir::new();
    let away = tmp.0.join("away");
    let path = away.to_str().unwrap();
    git(&r.f.repo, &["worktree", "add", "-q", "--detach", path]);
    std::fs::rename(&away, tmp.0.join("moved")).unwrap();
    // A hook that only works in the project's own folder.
    write_script(
        &hook(&r.f.repo, "post-checkout"),
        "#!/bin/sh\ntest -d .git\n",
    );
    finish(&r, &mut d);
    assert!(sync_failures(&d).is_empty(), "{}", first_error(&d));
    let head = r.f.head();
    assert_eq!(r.origin_sha("main"), head);
    assert_eq!(r.origin_sha("go-backend"), head);
    assert_eq!(git(&r.f.repo, &["rev-parse", "HEAD~1"]), theirs);
    assert_eq!(
        git(&r.f.repo, &["ls-tree", "-r", "--name-only", "HEAD"]),
        ".gitignore\nfeature.py\ntheirs.txt"
    );
    // The work tree and index followed, and nothing is left behind.
    assert_eq!(git(&r.f.repo, &["status", "--porcelain"]), "");
    assert!(r.f.repo.join("theirs.txt").exists());
    let list = git(&r.f.repo, &["worktree", "list", "--porcelain"]);
    assert_eq!(list.matches("worktree ").count(), 2, "{list}");
    assert!(list.contains("/away"), "{list}");
}

/// Go: `TestCommitMadeDuringTheRebaseIsNeitherPublishedNorLost`.
#[test]
fn commit_made_during_the_rebase_is_neither_published_nor_lost() {
    let _serial = serial();
    let r = new_remote_repo();
    let theirs = theirs_on_origin(&r);
    let mut d = r.pushing_daemon();
    write_script(&hook(&r.f.repo, "pre-rebase"), &sneak(&r));
    finish(&r, &mut d);
    assert_unclaimed_stays_here(&r);
    assert_eq!(r.origin_sha("main"), theirs);
    assert_eq!(sync_failures(&d), ["rebase"]);
    assert_eq!(first_error(&d), "HEAD moved during the rebase");
    assert_eq!(git(&r.f.repo, &["status", "--porcelain"]), "");
}

/// Go: `TestCommitsMadeBeforeTheReleaseArePublished`. They are part of the handoff.
#[test]
fn commits_made_before_the_release_are_published() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    std::fs::write(r.f.repo.join("own.py"), "own\n").unwrap();
    git(&r.f.repo, &["add", "."]);
    git(&r.f.repo, &["commit", "-q", "-m", "the agent's own"]);
    finish(&r, &mut d);
    assert!(sync_failures(&d).is_empty(), "{}", first_error(&d));
    assert_eq!(r.origin_sha("main"), r.f.head());
    assert_eq!(git(&r.origin, &["rev-list", "--count", "main"]), "3");
}

/// Go: `TestUncommittedWorkStopsThePushWithoutAutoCommit`.
#[test]
fn uncommitted_work_stops_the_push_without_auto_commit() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    d.config.git.auto_commit = false;
    std::fs::write(r.f.repo.join(".gitignore"), ".orchestra/\n*.log\n").unwrap();
    finish(&r, &mut d);
    assert_eq!(sync_failures(&d), ["rebase"]);
    assert_eq!(
        first_error(&d),
        "cannot rebase: there are uncommitted changes"
    );
    assert!(events_of(&d, EventType::GitSynced).is_empty());
}

/// Go: `TestHandoffShipsFromASubfolderOfTheRepository`.
#[test]
fn handoff_ships_from_a_subfolder_of_the_repository() {
    let _serial = serial();
    let mut r = new_remote_repo();
    let top = r.f.repo.clone();
    git(&top, &["rm", "-q", ".gitignore"]);
    std::fs::create_dir_all(top.join("sub")).unwrap();
    std::fs::write(top.join("sub").join("a.txt"), "a\n").unwrap();
    git(&top, &["add", "."]);
    git(&top, &["commit", "-q", "-m", "sub"]);
    git(&top, &["push", "-q", "origin", "main", "main:go-backend"]);
    theirs_on_origin(&r); // so that the rebase runs too
    r.f.repo = top.join("sub");
    let mut d = r.pushing_daemon();
    finish(&r, &mut d);
    assert!(skip_reasons(&d).is_empty(), "{:?}", skip_reasons(&d));
    assert!(sync_failures(&d).is_empty(), "{}", first_error(&d));
    assert_eq!(
        git(&top, &["ls-tree", "-r", "--name-only", "HEAD"]),
        "sub/a.txt\nsub/feature.py\ntheirs.txt"
    );
}

/// Go: `TestHandedOffFilesCommittedBySomeoneElseAreNotReportedAsPublished`. The daemon must
/// not take that for "nothing to commit" and report work as published that wasn't.
#[test]
fn handed_off_files_committed_by_someone_else_are_not_reported_as_published() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    let tmp = TempDir::new();
    // Runs while the daemon stages: the snapshots before it use another index.
    let script = r#"if [ -z "$GIT_INDEX_FILE" ] && [ ! -e .git/raced ]; then
  : > .git/raced
  export GIT_INDEX_FILE="$PWD/.git/race-index"
  git add . < /dev/null
  c=$(git commit-tree -p HEAD -m unclaimed "$(git write-tree)") && git update-ref HEAD "$c"
fi
"#;
    filter(&r, &tmp, "feature.py", "clean", script);
    finish(&r, &mut d);
    assert!(
        r.f.repo.join(".git").join("raced").exists(),
        "no other commit"
    );
    assert_eq!(sync_failures(&d), ["tree"]);
    assert_eq!(
        first_error(&d),
        "HEAD moved after the handoff; nothing was published"
    );
    assert!(events_of(&d, EventType::GitSynced).is_empty());
}

/// Go: `TestCommitMadeWhileTheFilesAreUpdatedIsKept`. Someone commits after the daemon looked
/// at main, while it updates the files to the rebased commit. Their commit stays, and the
/// update is taken back.
#[test]
fn commit_made_while_the_files_are_updated_is_kept() {
    let _serial = serial();
    let r = new_remote_repo();
    let theirs = theirs_on_origin(&r);
    let mut d = r.pushing_daemon();
    let tmp = TempDir::new();
    // Only in the project: in the temporary worktree .git is a file.
    let script = r#"if [ -d .git ] && [ ! -e .git/raced ]; then
  : > .git/raced
  c=$(git commit-tree -p HEAD -m unclaimed 'HEAD^{tree}') && git update-ref HEAD "$c"
fi
"#;
    filter(&r, &tmp, "theirs.txt", "smudge", script);
    finish(&r, &mut d);
    assert!(
        r.f.repo.join(".git").join("raced").exists(),
        "no other commit"
    );
    assert_unclaimed_stays_here(&r);
    assert_eq!(r.origin_sha("main"), theirs);
    assert_eq!(sync_failures(&d), ["rebase"]);
    assert_eq!(git(&r.f.repo, &["status", "--porcelain"]), "");
}

/// Go: `TestAnAmendedCommitIsNotUndone`. It is no longer the daemon's to undo.
#[test]
fn an_amended_commit_is_not_undone() {
    let _serial = serial();
    let f = new_repo();
    let mut d = f.daemon(LOCK_HELD);
    std::fs::write(f.repo.join("a.txt"), "a").unwrap();
    git(&f.repo, &["add", "."]);
    git(&f.repo, &["commit", "-q", "-m", "the daemon's"]);
    let own = f.head();
    git(&f.repo, &["commit", "-q", "--amend", "-m", "amended"]);
    let amended = f.head();
    assert!(!d.git.undo_commit(&own, &f.base_sha));
    assert_eq!(f.head(), amended);
}

/// Go: `TestSyncFailureHidesCredentials`. What git, a hook or the remote prints goes into the
/// event log, which agents read.
#[test]
fn sync_failure_hides_credentials() {
    let _serial = serial();
    let r = new_remote_repo();
    let mut d = r.pushing_daemon();
    write_script(
        &r.origin.join("hooks").join("pre-receive"),
        "#!/bin/sh\necho 'see https://user:made-up-secret@example.invalid/x' >&2\nexit 1\n",
    );
    finish(&r, &mut d);
    assert_eq!(sync_failures(&d), ["push"]);
    let error = first_error(&d);
    assert!(!error.contains("made-up-secret"), "{error}");
    assert!(error.contains("example.invalid"), "{error}");
}
