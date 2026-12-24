//! Each test names the Go test in `internal/gitsync` (`route_test.go`) it matches.

use super::*;
use crate::gitsync::tests::{TempDir, git};

fn route(fetch: &str, push: &str, pulls: &str, settings: &[(&str, &str)]) -> Route {
    Route {
        fetch: fetch.to_owned(),
        push: push.to_owned(),
        pull_requests: pulls.to_owned(),
        settings: settings
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        checked: Checked::default(),
    }
}

/// Go: `TestRouteChangesAndKey`.
#[test]
fn route_changes_and_key() {
    let ssh = &[("core.sshcommand", "1")][..];
    let a = route("A", "A", "", ssh);
    for (now, changes, key) in [
        (a.clone(), "", "A"),
        (route("B", "B", "", ssh), "pushes to B instead of A", "B"),
        (
            route("A", "B", "", ssh),
            "pushes to B instead of A",
            "B\0fetch A",
        ),
        (
            route("B", "A", "", ssh),
            "fetches from B instead of A",
            "A\0fetch B",
        ),
        (
            route("A", "A", "", &[("core.sshcommand", "2")]),
            "reaches A with changed Git settings (core.sshcommand)",
            "A\0core.sshcommand 2",
        ),
        (
            route("A", "A", "", &[]),
            "reaches A with changed Git settings (core.sshcommand)",
            "A\0core.sshcommand ",
        ),
        (
            route("B", "B", "", &[]),
            "pushes to B instead of A with changed Git settings (core.sshcommand)",
            "B\0core.sshcommand ",
        ),
        (route("", "", "", ssh), "pushes to nowhere instead of A", ""),
    ] {
        assert_eq!(now.changes(&a), changes);
        assert_eq!(now.key(&a), key, "{changes}");
    }
    // Nothing to compare with: all that decides where a push goes counts as new.
    let nothing = Route::default();
    assert_eq!(
        a.changes(&nothing),
        "pushes to A instead of nowhere with changed Git settings (core.sshcommand)"
    );
    assert_eq!(a.key(&nothing), "A\0core.sshcommand 1");
}

/// Go: `TestRouteKnowsWherePullRequestsOpen`.
#[test]
fn route_knows_where_pull_requests_open() {
    let (a, up) = (route("A", "A", "A", &[]), route("A", "A", "U", &[]));
    let elsewhere = "opens pull requests in U";
    for (now, before, changes, key, details) in [
        (a.clone(), &a, "", "A", ""),
        (
            route("B", "B", "B", &[]),
            &a,
            "pushes to B instead of A",
            "B",
            "",
        ),
        (
            up.clone(),
            &a,
            "opens pull requests in U instead of A",
            "A\0pull requests U",
            elsewhere,
        ),
        (up.clone(), &up, "", "A\0pull requests U", elsewhere),
        (
            a.clone(),
            &up,
            "opens pull requests in A instead of U",
            "A",
            "",
        ),
        (
            route("B", "A", "B", &[]),
            &a,
            "fetches from B instead of A and opens pull requests in B instead of A",
            "A\0fetch B\0pull requests B",
            "fetches from B and opens pull requests in B",
        ),
        (
            route("C", "B", "U", &[("http.proxy", "1")]),
            &a,
            "pushes to B instead of A, fetches from C instead of A and opens pull requests in U instead of A with changed Git settings (http.proxy)",
            "B\0fetch C\0pull requests U\0http.proxy 1",
            "fetches from C, opens pull requests in U and uses Git settings that can change the way there (http.proxy)",
        ),
    ] {
        assert_eq!(now.changes(before), changes);
        assert_eq!(now.key(before), key, "{changes}");
        assert_eq!(now.details(), details, "{changes}");
    }
    // Two push addresses are not one push address and something else that was agreed to.
    let two = route("A\nfetch B", "A\nfetch B", "", &[]);
    let one = route("B", "A", "", &[]);
    assert_ne!(two.key(&a), one.key(&a));
}

/// Go: `TestReadRouteTellsAMissingRemoteFromAFailure`. Only a missing remote may pass for
/// one: any other failure must not look harmless.
#[test]
fn read_route_tells_a_missing_remote_from_a_failure() {
    let failing = |at: &'static str| {
        move |args: &[&str]| {
            if args.join(" ").starts_with(at) {
                Err("git said no".to_owned())
            } else {
                Ok("x\n".to_owned())
            }
        }
    };
    let err = read_route(failing("remote get-url --push"), "origin").unwrap_err();
    assert_eq!(err, RouteError::NoRemote("git said no".to_owned()));
    assert_eq!(err.to_string(), "no such remote: git said no");
    for at in ["remote get-url --all", "config"] {
        let err = read_route(failing(at), "origin").unwrap_err();
        assert_eq!(err, RouteError::Failed("git said no".to_owned()), "{at}");
    }
}

/// Go: `TestReadRouteSeesWhatSteersAPush`.
#[test]
fn read_route_sees_what_steers_a_push() {
    let repo = TempDir::new();
    let config = |args: &[&str]| git(&repo.0, &[&["config"], args].concat());
    git(&repo.0, &["init", "-q", "."]);
    let e = Engine::new(repo.text());
    assert!(matches!(e.route("origin"), Err(RouteError::NoRemote(_))));
    let address = "https://me:secret@host.invalid/x.git";
    git(&repo.0, &["remote", "add", "origin", address]);
    let read = || e.route("origin").unwrap();
    let before = read();
    assert_eq!(before.push, "https://host.invalid/x.git");
    assert_eq!(before.fetch, before.push);
    for name in [
        "http.postBuffer",
        "user.email",
        "remote.origin.prune",
        "remote.origin.gh-resolved",
        "remote.other.vcs",
        "remote.origin.promisor",
        "remote.origin.partialclonefilter",
        "remote.origin.followRemoteHEAD",
        "remote.origin.glab-resolved",
        "lfs.https://host.invalid/x.git/info/lfs.access",
    ] {
        config(&[name, "1"]);
        assert_eq!(read().changes(&before), "", "{name}");
    }
    for name in [
        "remote.origin.receivepack",
        "remote.origin.vcs",
        "remote.origin.fetch",
        "core.sshCommand",
        "http.proxy",
        "core.askPass",
        "credential.helper",
        "credential.https://host.invalid.helper",
        "push.recurseSubmodules",
        "lfs.url",
        "lfs.pushurl",
        "http.https://host.invalid/.sslVerify",
        "http.curloptResolve",
    ] {
        config(&[name, "a-secret-value"]);
        let (change, key) = (read().changes(&before), read().key(&before));
        assert!(
            change.to_lowercase().contains(&name.to_lowercase()),
            "{name}: {change:?}"
        );
        assert!(!(change + &key).contains("a-secret-value"), "{name}");
        config(&["--unset-all", name]);
        if name == "remote.origin.fetch" {
            config(&[name, "+refs/heads/*:refs/remotes/origin/*"]);
        }
    }
    assert_eq!(read().changes(&before), "", "after undoing everything");

    // Two settings whose names differ only in what is hidden both count.
    config(&["http.https://a:b@host.invalid/.proxy", "one"]);
    let one = read();
    config(&["http.https://c:d@host.invalid/.proxy", "two"]);
    let two = read();
    assert_ne!(one.changes(&before), "");
    assert_ne!(two.changes(&one), "");
    assert_eq!(read().changes(&two), "", "the same settings read again");
}
