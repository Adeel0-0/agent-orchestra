//! Each test names the Go test in `internal/gitsync` (`snapshot_test.go`) it matches.

use super::super::tests::{TempDir, git};
use super::*;

/// Go: `newTestRepo`.
fn new_test_repo() -> TempDir {
    let repo = TempDir::new();
    git(&repo.0, &["init", "-q", "-b", "main"]);
    git(&repo.0, &["config", "user.email", "t@example.com"]);
    git(&repo.0, &["config", "user.name", "t"]);
    repo
}

fn write(repo: &TempDir, name: &str, text: &str) {
    let path = repo.0.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn staged(repo: &TempDir) -> String {
    git(&repo.0, &["diff", "--cached", "--name-only"])
}

fn excluding_runtime(repo: &TempDir) -> Engine {
    let mut e = Engine::new(repo.text());
    ".orchestra".clone_into(&mut e.exclude);
    e
}

/// Go: `TestSnapshotLeavesTheIndexAsItIs`. The snapshot is the tree `git add .` would
/// stage, read without touching the real index.
#[test]
fn snapshot_leaves_the_index_as_it_is() {
    let repo = new_test_repo();
    write(&repo, "a.txt", "1");
    git(&repo.0, &["add", "."]);
    git(&repo.0, &["commit", "-q", "-m", "a"]);
    write(&repo, "a.txt", "2");
    write(&repo, "staged.txt", "s");
    git(&repo.0, &["add", "staged.txt"]);
    write(&repo, "new.txt", "n");
    let index = repo.0.join(".git").join("index");
    let before = fs::read(&index).unwrap();

    let snap = Engine::new(repo.text()).snapshot().unwrap();
    assert_eq!(snap.head, git(&repo.0, &["rev-parse", "HEAD"]));
    assert!(
        fs::read(&index).unwrap() == before,
        "the snapshot changed the real index"
    );
    assert_eq!(staged(&repo), "staged.txt");
    git(&repo.0, &["add", "."]);
    assert_eq!(snap.tree, git(&repo.0, &["write-tree"]));
}

/// Go: `TestSnapshotBeforeTheFirstCommit`.
#[test]
fn snapshot_before_the_first_commit() {
    let repo = new_test_repo();
    write(&repo, "a.txt", "1");
    let snap = Engine::new(repo.text()).snapshot().unwrap();
    assert!(snap.head.is_empty() && !snap.tree.is_empty(), "{snap:?}");
    assert!(
        !repo.0.join(".git").join("index").exists(),
        "the snapshot made a real index"
    );
}

/// Go: `TestRuntimeFolderIsLeftOutOfSnapshotAndStaging`.
#[test]
fn runtime_folder_is_left_out_of_snapshot_and_staging() {
    let repo = new_test_repo();
    write(&repo, "a.txt", "1");
    let mut e = excluding_runtime(&repo);
    let before = e.snapshot().unwrap();
    write(&repo, ".orchestra/events.jsonl", "{}\n");
    assert_eq!(e.snapshot().unwrap(), before);
    assert!(e.stage_all(), "{}", e.last_error);
    assert_eq!(staged(&repo), "a.txt");
    assert_eq!(e.staged_tree(), before.tree);
    assert_eq!(e.changed_between(&e.head_tree(), &before.tree), ["a.txt"]);
}

/// Go: `TestTrackedFileInTheRuntimeFolderIsStaged`.
#[test]
fn tracked_file_in_the_runtime_folder_is_staged() {
    let repo = new_test_repo();
    write(&repo, ".orchestra/config.json", "{}");
    git(&repo.0, &["add", "."]);
    git(&repo.0, &["commit", "-q", "-m", "config"]);
    write(&repo, ".orchestra/config.json", r#"{"a":1}"#);
    write(&repo, ".orchestra/events.jsonl", "{}\n");
    let mut e = excluding_runtime(&repo);
    assert!(e.stage_all(), "{}", e.last_error);
    assert_eq!(staged(&repo), ".orchestra/config.json");
}

/// Go: `TestRuntimeFolderIsLeftOutBeforeTheFirstCommit`.
#[test]
fn runtime_folder_is_left_out_before_the_first_commit() {
    let repo = new_test_repo();
    write(&repo, "a.txt", "1");
    write(&repo, ".orchestra/events.jsonl", "{}\n");
    let mut e = excluding_runtime(&repo);
    assert!(e.stage_all(), "{}", e.last_error);
    assert_eq!(staged(&repo), "a.txt");
}

/// Go: `TestUndoCommitLeavesABranchThatMoved`.
#[test]
fn undo_commit_leaves_a_branch_that_moved() {
    let repo = new_test_repo();
    write(&repo, "a.txt", "1");
    let head = || git(&repo.0, &["rev-parse", "HEAD"]);
    let commit = |name| git(&repo.0, &["commit", "-q", "--allow-empty", "-m", name]);
    git(&repo.0, &["add", "."]);
    commit("base");
    let base = head();
    commit("ours");
    let ours = head();
    commit("someone else's");
    let theirs = head();
    let mut e = Engine::new(repo.text());
    assert!(!e.undo_commit(&base), "undid a commit that isn't the tip");
    assert_eq!(e.last_error, "HEAD moved since the commit; not undoing it");
    assert_eq!(head(), theirs);
    git(&repo.0, &["reset", "-q", "--soft", &ours]);
    assert!(e.undo_commit(&base), "{}", e.last_error);
    assert_eq!(head(), base);
}

/// No Go test: undoing the very first commit leaves a branch without commits, and the
/// files staged.
#[test]
fn undo_the_first_commit() {
    let repo = new_test_repo();
    write(&repo, "a.txt", "1");
    git(&repo.0, &["add", "."]);
    git(&repo.0, &["commit", "-q", "-m", "first"]);
    let mut e = Engine::new(repo.text());
    assert!(e.undo_commit(""), "{}", e.last_error);
    assert_eq!(e.head_tree(), "");
    assert_eq!(git(&repo.0, &["ls-files"]), "a.txt");
}

/// No Go test: the copy of the index is private to this user, and nothing is left behind.
#[test]
fn scratch_folders_are_private_and_removed() {
    let tmp = Scratch::new("orchestra-index-").unwrap();
    let path = std::path::PathBuf::from(&tmp.0);
    write_private(&tmp.file("index"), b"x").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &std::path::Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o700);
        assert_eq!(mode(&path.join("index")), 0o600);
    }
    drop(tmp);
    assert!(!path.exists());
}
