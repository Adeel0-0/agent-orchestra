//! Any agent can change where a remote points: worktrees share the project's Git settings, so
//! a session elsewhere is enough. The daemon must not fetch from, rebase onto or push to an
//! address that changed after it started. Each test names the Go test in `internal/daemon`
//! (`remote_address_test.go`) it matches.
//!
//! Go's tests keep the daemon running on another thread. Here `start` runs once with a stop
//! already given, which looks at the remote, and `tick` then does what the loop would.

use super::gitsync_tests::{Remote, first_error, new_remote_repo, sync_failures};
use super::hardening_tests::start_once;
use super::publish_tests::write_script;
use super::*;

/// Go: `otherOrigin`, another repository with the same commits.
fn other_origin(r: &Remote) -> PathBuf {
    let other = r.origin.with_file_name("other.git");
    let (from, to) = (r.origin.to_str().unwrap(), other.to_str().unwrap());
    git(&r.f.repo, &["clone", "-q", "--bare", from, to]);
    other
}

fn started(r: &Remote) -> Daemon {
    let mut d = r.pushing_daemon();
    start_once(&mut d).unwrap();
    d
}

fn finish(r: &Remote, d: &mut Daemon) {
    r.f.agent_finishes(d, "complete");
    tick(d);
}

fn assert_nothing_published(r: &Remote, d: &Daemon) {
    assert_eq!(r.f.head(), r.f.base_sha, "committed");
    assert_eq!(r.origin_sha("main"), r.f.base_sha);
    assert_eq!(r.origin_sha("go-backend"), r.f.base_sha);
    assert!(events_of(d, EventType::GitSynced).is_empty());
}

fn slashed(path: &Path) -> String {
    path.to_str().unwrap().replace('\\', "/")
}

/// Go: `TestHandoffIsNotPublishedToAnAddressChangedWhileTheDaemonRuns` (5 cases).
#[test]
fn handoff_is_not_published_to_an_address_changed_while_the_daemon_runs() {
    let _serial = serial();
    // OTHER and ORIGIN stand for the two addresses; then the setting that the failure names,
    // or "" if it names both addresses.
    let cases: [(&[&str], &str); 5] = [
        (&["remote", "set-url", "origin", "OTHER"], ""),
        (&["config", "remote.origin.pushurl", "OTHER"], ""),
        (&["config", "url.OTHER.insteadOf", "ORIGIN"], ""),
        // The address stays the same, but git runs this instead of the real receive-pack.
        (
            &["config", "remote.origin.receivepack", "OTHER"],
            "remote.origin.receivepack",
        ),
        // git leaves the branch out and reports success.
        (
            &["config", "push.recurseSubmodules", "only"],
            "push.recursesubmodules",
        ),
    ];
    for (args, names) in cases {
        let r = new_remote_repo();
        let other = other_origin(&r);
        let (origin, other_text) = (r.origin.to_str().unwrap(), other.to_str().unwrap());
        let mut d = started(&r);
        let args: Vec<String> = args
            .iter()
            .map(|a| a.replace("OTHER", other_text).replace("ORIGIN", origin))
            .collect();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        git(&r.f.repo, &args);
        finish(&r, &mut d);

        assert_eq!(sync_failures(&d), ["remote"], "{args:?}");
        let msg = first_error(&d);
        assert!(
            msg.starts_with("since the daemon started, remote 'origin' has changed: it now ")
                && msg.ends_with("; check it, then restart the daemon to accept it"),
            "{msg}"
        );
        if names.is_empty() {
            assert!(msg.contains(other_text) && msg.contains(origin), "{msg}");
        } else {
            assert!(msg.contains(names), "{msg}");
        }
        assert_nothing_published(&r, &d);
        assert_eq!(git(&other, &["rev-parse", "main"]), r.f.base_sha);
    }
}

/// Go: `TestHandoffIsNotRebasedOntoAnAddressChangedWhileTheDaemonRuns`. Taking commits from
/// somewhere else and pushing them to the right place is as bad.
#[test]
fn handoff_is_not_rebased_onto_an_address_changed_while_the_daemon_runs() {
    let _serial = serial();
    let r = new_remote_repo();
    let other = other_origin(&r);
    let origin = r.origin.to_str().unwrap();
    git(&r.f.repo, &["config", "remote.origin.pushurl", origin]);
    let mut d = started(&r);
    // Pushes still go to origin.
    let other = other.to_str().unwrap();
    git(&r.f.repo, &["config", "remote.origin.url", other]);
    finish(&r, &mut d);
    assert_eq!(sync_failures(&d), ["remote"]);
    assert_nothing_published(&r, &d);
}

/// Go: `TestAnAddressChangedDuringTheCommitIsCaughtBeforeThePush`. Committing runs hooks and
/// takes time, so the address is checked again before the push.
#[test]
fn an_address_changed_during_the_commit_is_caught_before_the_push() {
    let _serial = serial();
    let r = new_remote_repo();
    let other = other_origin(&r);
    let mut d = started(&r);
    write_script(
        &r.f.repo.join(".git").join("hooks").join("pre-commit"),
        &format!(
            "#!/bin/sh\ngit config remote.origin.pushurl '{}'\n",
            slashed(&other)
        ),
    );
    finish(&r, &mut d);
    assert_eq!(sync_failures(&d), ["remote"]);
    assert_eq!(events_of(&d, EventType::GitCommitted).len(), 1);
    assert_eq!(git(&other, &["rev-parse", "main"]), r.f.base_sha);
    assert_eq!(r.origin_sha("main"), r.f.base_sha);
}

/// Go: `TestAnAddressChangedAfterTheFirstPushStopsTheSyncBranches`. They are pushed one after
/// the other: each time the address is checked first.
#[test]
fn an_address_changed_after_the_first_push_stops_the_sync_branches() {
    let _serial = serial();
    let r = new_remote_repo();
    let other = other_origin(&r);
    let mut d = started(&r);
    write_script(
        &r.origin.join("hooks").join("post-receive"),
        &format!(
            "#!/bin/sh\nunset GIT_DIR\ngit -C '{}' config remote.origin.pushurl '{}'\n",
            slashed(&r.f.repo),
            slashed(&other)
        ),
    );
    finish(&r, &mut d);
    assert_eq!(sync_failures(&d), ["remote"]);
    assert_ne!(r.origin_sha("main"), r.f.base_sha, "nothing was pushed");
    assert_eq!(git(&other, &["rev-parse", "go-backend"]), r.f.base_sha);
}

/// Go: `TestRestartingTheDaemonAcceptsTheNewAddress`.
#[test]
fn restarting_the_daemon_accepts_the_new_address() {
    let _serial = serial();
    let r = new_remote_repo();
    let other = other_origin(&r);
    let mut d = started(&r);
    let url = other.to_str().unwrap();
    git(&r.f.repo, &["remote", "set-url", "origin", url]);
    start_once(&mut d).unwrap();
    finish(&r, &mut d);
    assert!(sync_failures(&d).is_empty(), "{}", first_error(&d));
    assert_eq!(git(&other, &["rev-parse", "main"]), r.f.head());
    assert_ne!(r.f.head(), r.f.base_sha);
}

/// Go: `TestAChangedAddressDoesNotMatterWithoutPushing`.
#[test]
fn a_changed_address_does_not_matter_without_pushing() {
    let _serial = serial();
    let r = new_remote_repo();
    let other = other_origin(&r);
    let mut d = r.pushing_daemon();
    d.config.git.auto_push = false;
    start_once(&mut d).unwrap();
    let url = other.to_str().unwrap();
    git(&r.f.repo, &["remote", "set-url", "origin", url]);
    finish(&r, &mut d);
    assert!(sync_failures(&d).is_empty(), "{}", first_error(&d));
    assert_eq!(events_of(&d, EventType::GitSynced).len(), 1);
}

/// No Go test: a remote that isn't there at the start or later is left to `git fetch` to
/// report; one that goes away, or that can't be read, is a change.
#[test]
fn a_missing_remote_is_only_a_change_when_there_was_one() {
    let _serial = serial();
    let r = new_remote_repo();
    git(&r.f.repo, &["remote", "remove", "origin"]);
    let mut d = started(&r);
    finish(&r, &mut d);
    assert_eq!(sync_failures(&d), ["fetch"]);

    let r = new_remote_repo();
    let mut d = started(&r);
    git(&r.f.repo, &["remote", "remove", "origin"]);
    finish(&r, &mut d);
    assert_eq!(sync_failures(&d), ["remote"]);
    assert!(
        first_error(&d).contains("pushes to nowhere instead of "),
        "{}",
        first_error(&d)
    );
}

/// Go: the new commit in `other` that the tests below must not see on main.
fn commit_not_ours(other: &Path) {
    let clone = other.with_file_name("clone");
    let (from, to) = (other.to_str().unwrap(), clone.to_str().unwrap());
    git(other, &["clone", "-q", from, to]);
    git(&clone, &["config", "user.name", "x"]);
    git(&clone, &["config", "user.email", "x@example.com"]);
    git(&clone, &["commit", "-q", "--allow-empty", "-m", "not ours"]);
    git(&clone, &["push", "-q", "origin", "main"]);
}

#[track_caller]
fn assert_not_taken(r: &Remote, d: &Daemon) {
    let log = git(&r.f.repo, &["log", "--format=%s", "--all"]);
    assert!(!log.contains("not ours"), "{log}");
    assert_eq!(sync_failures(d), ["remote"], "{}", first_error(d));
    assert_eq!(r.origin_sha("main"), r.f.base_sha, "something was pushed");
}

/// Go: `TestAnAddressChangedAfterTheLastCheckGetsNothing`. Git reads the settings again when it
/// pushes, and then refuses any other address.
#[cfg(unix)]
#[test]
fn an_address_changed_after_the_last_check_gets_nothing() {
    let dir = TempDir::new();
    let Some(race) = crate::test_child::racing_git(
        "daemon::tests::remote_tests::an_address_changed_after_the_last_check_gets_nothing",
        &dir.0,
    ) else {
        return;
    };
    let _serial = serial();
    let r = new_remote_repo();
    let other = other_origin(&r);
    let mut d = started(&r);
    let (repo, to) = (r.f.repo.display(), other.display());
    race.before(
        "push",
        &format!("git -C '{repo}' remote set-url origin '{to}'"),
    );
    finish(&r, &mut d);
    race.assert_raced();
    assert_eq!(git(&other, &["rev-parse", "main"]), r.f.base_sha);
    assert_eq!(r.origin_sha("main"), r.f.base_sha);
    // The failure names the change, not just a push that failed.
    assert_eq!(sync_failures(&d), ["remote"], "{}", first_error(&d));
}

/// Go: `TestCommitsFromAChangedAddressAreNotTaken` ("during the commit"). Commits from an
/// address that changed must not end up under the local main either: a later sync would push
/// them to the right one.
#[test]
fn commits_from_a_changed_address_are_not_taken() {
    let _serial = serial();
    let r = new_remote_repo();
    let other = other_origin(&r);
    commit_not_ours(&other);
    let mut d = started(&r);
    write_script(
        &r.f.repo.join(".git").join("hooks").join("pre-commit"),
        &format!(
            "#!/bin/sh\ngit config remote.origin.url '{}'\n",
            slashed(&other)
        ),
    );
    finish(&r, &mut d);
    assert_not_taken(&r, &d);
}

/// Go: `TestCommitsFromAChangedAddressAreNotTaken` ("just before the fetch").
#[cfg(unix)]
#[test]
fn commits_from_an_address_changed_just_before_the_fetch_are_not_taken() {
    let dir = TempDir::new();
    let Some(race) = crate::test_child::racing_git(
        "daemon::tests::remote_tests::commits_from_an_address_changed_just_before_the_fetch_are_not_taken",
        &dir.0,
    ) else {
        return;
    };
    let _serial = serial();
    let r = new_remote_repo();
    let other = other_origin(&r);
    commit_not_ours(&other);
    let mut d = started(&r);
    let (repo, to) = (r.f.repo.display(), other.display());
    race.before(
        "fetch",
        &format!("git -C '{repo}' remote set-url origin '{to}'"),
    );
    finish(&r, &mut d);
    race.assert_raced();
    assert_not_taken(&r, &d);
}

/// Go: `TestABranchFetchedFromAChangedAddressIsNotRebasedOnto`. Someone changes the address and
/// fetches from it right after the daemon's own fetch, which moves the branch that the daemon
/// is about to put main on.
#[test]
fn a_branch_fetched_from_a_changed_address_is_not_rebased_onto() {
    let _serial = serial();
    let r = new_remote_repo();
    let other = other_origin(&r);
    commit_not_ours(&other);
    // So that the daemon's fetch moves the branch.
    let theirs = r.origin.with_file_name("theirs");
    git(
        &r.origin,
        &[
            "clone",
            "-q",
            r.origin.to_str().unwrap(),
            theirs.to_str().unwrap(),
        ],
    );
    git(&theirs, &["config", "user.name", "x"]);
    git(&theirs, &["config", "user.email", "x@example.com"]);
    git(&theirs, &["commit", "-q", "--allow-empty", "-m", "theirs"]);
    git(&theirs, &["push", "-q", "origin", "main"]);
    let mut d = started(&r);
    write_script(
        &r.f.repo
            .join(".git")
            .join("hooks")
            .join("reference-transaction"),
        &format!(
            "#!/bin/sh\n[ \"$1\" = committed ] && [ ! -e .git/raced ] && grep -q \
             refs/remotes/origin/main || exit 0\n: > .git/raced\ngit remote set-url origin '{}' && \
             git fetch -q origin\n",
            slashed(&other)
        ),
    );
    finish(&r, &mut d);
    let log = git(&r.f.repo, &["log", "--format=%s", "origin/main"]);
    assert!(log.contains("not ours"), "no other fetch: {log}");
    let log = git(&r.f.repo, &["log", "--format=%s", "main"]);
    assert!(!log.contains("not ours"), "{log}");
    assert_eq!(sync_failures(&d), ["remote"], "{}", first_error(&d));
}

/// Go: `TestARemoteThatComesAndGoesIsNotTrusted`. The daemon began without a remote, which
/// leaves nothing to compare with. One that is there just for the fetch must not decide what
/// main is put on.
#[cfg(unix)]
#[test]
fn a_remote_that_comes_and_goes_is_not_trusted() {
    let dir = TempDir::new();
    let Some(race) = crate::test_child::racing_git(
        "daemon::tests::remote_tests::a_remote_that_comes_and_goes_is_not_trusted",
        &dir.0,
    ) else {
        return;
    };
    let _serial = serial();
    let r = new_remote_repo();
    git(&r.f.repo, &["remote", "remove", "origin"]);
    let mut d = started(&r);
    let (repo, to) = (r.f.repo.display(), r.origin.display());
    race.before(
        "fetch",
        &format!("git -C '{repo}' remote add origin '{to}'"),
    );
    write_script(
        &r.f.repo
            .join(".git")
            .join("hooks")
            .join("reference-transaction"),
        "#!/bin/sh\n[ \"$1\" = committed ] && grep -q refs/remotes/origin/main && git config \
         --remove-section remote.origin\nexit 0\n",
    );
    finish(&r, &mut d);
    race.assert_raced();
    assert_eq!(sync_failures(&d), ["remote"], "{}", first_error(&d));
    assert!(first_error(&d).contains("came and went"));
}

/// No Go test: main is put on the commit that was there before the last look at the address,
/// not on whatever the fetched branch is by the time of the rebase.
#[cfg(unix)]
#[test]
fn a_branch_moved_after_it_was_read_is_not_followed() {
    let dir = TempDir::new();
    let Some(race) = crate::test_child::racing_git(
        "daemon::tests::remote_tests::a_branch_moved_after_it_was_read_is_not_followed",
        &dir.0,
    ) else {
        return;
    };
    let _serial = serial();
    let r = new_remote_repo();
    let other = other_origin(&r);
    commit_not_ours(&other);
    let mut d = started(&r);
    let (repo, from) = (r.f.repo.display(), other.display());
    // The first command of the last look at the address.
    race.after_then_before(
        "fetch",
        "get-url",
        &format!("git -C '{repo}' fetch -q '{from}' +main:refs/remotes/origin/main"),
    );
    finish(&r, &mut d);
    race.assert_raced();
    assert!(sync_failures(&d).is_empty(), "{}", first_error(&d));
    let log = git(&r.origin, &["log", "--format=%s", "main"]);
    assert!(!log.contains("not ours"), "{log}");
    assert_eq!(r.origin_sha("main"), r.f.head());
}
