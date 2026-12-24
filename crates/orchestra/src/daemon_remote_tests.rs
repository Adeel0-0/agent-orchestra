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
