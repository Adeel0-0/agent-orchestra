//! Each test names the Go test in `internal/gitsync` (`pin_test.go`) it matches. It covers
//! both ways to go exactly where a route led: the pin for a fetch and the guard for a push.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::*;
use crate::gitsync::tests::{TempDir, git};
use crate::gitsync::{Engine, PushGuard};

/// Go: `routeFixture`, a repository whose origin is `mine`, with one commit that is there and
/// a newer one that is not.
struct Fixture {
    _tmp: TempDir,
    repo: PathBuf,
    mine: PathBuf,
    other: PathBuf,
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn slashed(path: &Path) -> String {
    text(path).replace('\\', "/")
}

impl Fixture {
    /// Go: `newRouteFixture`.
    fn new() -> Self {
        let tmp = TempDir::new();
        let at = |name: &str| tmp.0.join(name);
        let (repo, mine, other) = (at("repo"), at("mine.git"), at("other.git"));
        git(&tmp.0, &["init", "-q", "-b", "main", text(&repo)]);
        for bare in [&mine, &other] {
            git(&tmp.0, &["init", "-q", "--bare", "-b", "main", text(bare)]);
        }
        let f = Self {
            _tmp: tmp,
            repo,
            mine,
            other,
        };
        f.git(&["config", "user.email", "t@example.com"]);
        f.git(&["config", "user.name", "t"]);
        f.git(&["commit", "-q", "--allow-empty", "-m", "one"]);
        f.git(&["remote", "add", "origin", text(&f.mine)]);
        f.git(&["push", "-q", "origin", "main"]);
        f.git(&["commit", "-q", "--allow-empty", "-m", "two"]);
        f
    }

    fn git(&self, args: &[&str]) -> String {
        git(&self.repo, args)
    }

    fn engine(&self) -> Engine {
        Engine::new(text(&self.repo))
    }

    fn route(&self) -> Route {
        self.engine().route("origin").unwrap()
    }

    /// Writes one of the project's hooks.
    fn hook(&self, name: &str, script: &str) {
        let path = self.repo.join(".git").join("hooks").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("#!/bin/sh\n{script}")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    /// What a hook wrote to a file in `.git`.
    fn note(&self, name: &str) -> String {
        std::fs::read_to_string(self.repo.join(".git").join(name)).unwrap_or_default()
    }

    /// Changes that lead origin somewhere else after its route was read (Go: `redirects`).
    fn redirects(&self) -> Vec<Vec<String>> {
        let (mine, other) = (text(&self.mine), text(&self.other));
        let short = |path: &str| path.strip_suffix(".git").unwrap().to_owned();
        let rule = |to: &str| format!("url.{to}.insteadOf");
        vec![
            words(&["remote", "set-url", "origin", other]),
            words(&["config", &rule(other), mine]),
            words(&["config", &rule(&short(other)), &short(mine)]),
        ]
    }
}

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

fn change(f: &Fixture, args: &[String]) {
    f.git(&args.iter().map(String::as_str).collect::<Vec<_>>());
}

/// Go: `TestAFetchGoesWhereTheRouteLed` (5 cases).
#[test]
fn a_fetch_goes_where_the_route_led() {
    let changes = |f: &Fixture| {
        let mut all = f.redirects();
        all.push(words(&["config", "remote.origin.uploadpack", "false"]));
        all.push(words(&["remote", "remove", "origin"]));
        all
    };
    for i in 0..5 {
        let f = Fixture::new();
        let route = f.route();
        let args = &changes(&f)[i];
        change(&f, args);
        f.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
        let config = f.note("config");
        let mut e = f.engine();
        assert!(
            e.fetch(&route.fetch_from("origin")),
            "{args:?}: {}",
            e.last_error
        );
        // The usual refs are updated, and nothing of the temporary remote stays.
        assert_eq!(
            f.git(&["for-each-ref", "--format=%(refname)"]),
            "refs/heads/main\nrefs/remotes/origin/main",
            "{args:?}"
        );
        assert_eq!(f.note("config"), config, "{args:?}");
    }
}

/// Go: `TestAPinKeepsSettingsFromTheEnvironment`. Settings that Orchestra's own environment
/// gives git stay in force beside the pin.
#[test]
fn a_pin_keeps_settings_from_the_environment() {
    let dir = TempDir::new();
    let mine = dir.0.join("mine.git");
    let vars = [
        ("GIT_CONFIG_COUNT", "1".into()),
        (
            "GIT_CONFIG_KEY_0",
            format!("url.{}.insteadOf", text(&mine)).into(),
        ),
        ("GIT_CONFIG_VALUE_0", "from-the-environment:".into()),
    ];
    let test = "gitsync::pin::tests::a_pin_keeps_settings_from_the_environment";
    let Some(dir) = crate::test_child::in_child_with(test, &dir.0, &vars) else {
        return;
    };
    let f = Fixture::new();
    let (from, to) = (text(&f.mine), dir.join("mine.git"));
    git(&dir, &["clone", "-q", "--bare", from, text(&to)]);
    f.git(&["remote", "set-url", "origin", "from-the-environment:"]);
    let pin = f.route().fetch_from("origin");
    assert!(!pin.env.contains_key("GIT_CONFIG_KEY_0"));
    assert!(pin.env.contains_key("GIT_CONFIG_KEY_1"));
    let mut e = f.engine();
    assert!(e.fetch(&pin), "{}", e.last_error);
}

/// Go: `TestAFetchByNameWithoutAPin`. Without anything to pin, git gets the remote's name: no
/// route, or a remote in a file of the old kind, of which the settings know nothing.
#[test]
fn a_fetch_by_name_without_a_pin() {
    let pin = Route::default().fetch_from("origin");
    assert!(pin.remote == "origin" && pin.env.is_empty());

    let f = Fixture::new();
    f.git(&["remote", "remove", "origin"]);
    let dir = f.repo.join(".git").join("remotes");
    std::fs::create_dir_all(&dir).unwrap();
    let old = format!(
        "URL: {}\nPull: refs/heads/main:refs/remotes/origin/main\n",
        text(&f.mine)
    );
    std::fs::write(dir.join("origin"), old).unwrap();
    // A newer git may no longer read such files.
    match f.engine().route("origin") {
        Ok(route) => assert_eq!(route.fetch_from("origin").remote, "origin"),
        Err(err) => eprintln!("SKIP a_fetch_by_name_without_a_pin (old file): {err}"),
    }
}

/// Go: `TestAPushGoesNowhereElse` (5 cases). Git itself refuses a push that would go anywhere
/// but where the route led.
#[test]
fn a_push_goes_nowhere_else() {
    let changes = |f: &Fixture| {
        let (mine, other) = (text(&f.mine), text(&f.other));
        let mut all = f.redirects();
        all.push(words(&["config", "remote.origin.pushurl", other]));
        all.push(words(&[
            "config",
            &format!("url.{other}.pushInsteadOf"),
            mine,
        ]));
        all
    };
    for i in 0..5 {
        let f = Fixture::new();
        let (route, before) = (f.route(), git(&f.mine, &["rev-parse", "main"]));
        let args = &changes(&f)[i];
        change(&f, args);
        let mut e = f.engine();
        assert!(
            !e.fast_forward_branch("main", "main", "origin", &route)
                && e.last_error.contains("changed after it was checked"),
            "{args:?}: {}",
            e.last_error
        );
        assert_eq!(git(&f.other, &["for-each-ref"]), "", "{args:?}");
        assert_eq!(git(&f.mine, &["rev-parse", "main"]), before, "{args:?}");
    }
}

/// Go: `TestAGuardedPushIsTheUsualPush`. With nothing changed, a guarded push is the usual
/// push: every address, the project's own settings and rewriting rules, and its hooks, which
/// see the remote's own name.
#[test]
fn a_guarded_push_is_the_usual_push() {
    let f = Fixture::new();
    let folder = f.mine.parent().unwrap().join("");
    f.git(&[
        "config",
        &format!("url.{}.insteadOf", text(&folder)),
        "short:",
    ]);
    for url in ["short:mine.git", "short:other.git"] {
        f.git(&["config", "--add", "remote.origin.pushurl", url]);
    }
    f.hook("pre-push", "echo \"$1 $(cut -d' ' -f3)\" >> .git/pushed\n");
    f.hook("reference-transaction", "echo \"$1\" >> .git/noted\n");
    let mut e = f.engine();
    assert!(
        e.fast_forward_branch("main", "main", "origin", &f.route()),
        "{}",
        e.last_error
    );
    let want = f.git(&["rev-parse", "main"]);
    for repo in [&f.mine, &f.other] {
        assert_eq!(git(repo, &["rev-parse", "main"]), want, "{repo:?}");
    }
    assert_eq!(f.git(&["rev-parse", "origin/main"]), want);
    assert_eq!(
        f.note("pushed"),
        "origin refs/heads/main\norigin refs/heads/main\n"
    );
    assert!(f.note("noted").contains("committed"));
    for entry in std::fs::read_dir(f.repo.join(".git")).unwrap() {
        let name = entry.unwrap().file_name();
        assert!(
            !name.to_string_lossy().starts_with("orchestra-push-"),
            "left behind: {name:?}"
        );
    }

    // Its hook can still stop the push.
    f.hook("pre-push", "[ \"$1\" != origin ]\n");
    f.git(&["commit", "-q", "--allow-empty", "-m", "three"]);
    assert!(!e.fast_forward_branch("main", "main", "origin", &f.route()));
}

/// Go: `TestAGuardedPushWorksWithGitLFS`. Git LFS compares with what is on the remote by its
/// name: a push of old commits to a new branch must not need old files that are only on the
/// server.
#[test]
fn a_guarded_push_works_with_git_lfs() {
    let lfs = Command::new("git").args(["lfs", "version"]).output();
    if !lfs.is_ok_and(|out| out.status.success()) {
        eprintln!("SKIP a_guarded_push_works_with_git_lfs: git-lfs is not installed");
        return;
    }
    let f = Fixture::new();
    f.git(&["lfs", "install", "--local"]);
    let attributes = "*.bin filter=lfs diff=lfs merge=lfs -text\n";
    std::fs::write(f.repo.join(".gitattributes"), attributes).unwrap();
    std::fs::write(f.repo.join("a.bin"), "large").unwrap();
    f.git(&["add", "."]);
    f.git(&["commit", "-q", "-m", "large file"]);
    f.git(&["push", "-q", "origin", "main"]);
    std::fs::remove_dir_all(f.repo.join(".git").join("lfs").join("objects")).unwrap();
    let mut e = f.engine();
    assert!(
        e.fast_forward_branch("new", "main", "origin", &f.route()),
        "{}",
        e.last_error
    );
}

/// Go: `TestTheGuardDoesNotFollowTheProjectsHook`. The project's hook may push somewhere else
/// itself, or run tests that do.
#[test]
fn the_guard_does_not_follow_the_projects_hook() {
    let f = Fixture::new();
    f.hook(
        "pre-push",
        &format!(
            "[ -z \"$BACKUP\" ] || exit 0\nexport BACKUP=1\ngit rev-parse --git-path hooks > \
             .git/hooks-path\nenv | grep ^ORCHESTRA_ > .git/left\ngit push -q '{}' main\n",
            slashed(&f.other)
        ),
    );
    let mut e = f.engine();
    assert!(
        e.fast_forward_branch("main", "main", "origin", &f.route()),
        "{}",
        e.last_error
    );
    let want = f.git(&["rev-parse", "main"]);
    for repo in [&f.mine, &f.other] {
        assert_eq!(git(repo, &["rev-parse", "main"]), want, "{repo:?}");
    }
    assert_eq!(f.note("hooks-path").trim(), ".git/hooks");
    // In a child of `cargo test` this crate's own test variables are there too.
    let left = f.note("left");
    let guards = |line: &&str| !line.starts_with("ORCHESTRA_TEST_");
    assert_eq!(left.lines().find(guards), None);
}

/// Go: `TestAPushRunsTheProgramThatWasChecked`. The address can stay the same while git runs
/// another program there.
#[test]
fn a_push_runs_the_program_that_was_checked() {
    let to_other = |f: &Fixture| {
        let program = format!("sh -c 'exec git-receive-pack \"{}\"' x", slashed(&f.other));
        f.git(&["config", "remote.origin.receivepack", &program]);
    };
    let f = Fixture::new();
    let route = f.route();
    to_other(&f);
    let mut e = f.engine();
    assert!(
        e.fast_forward_branch("main", "main", "origin", &route),
        "{}",
        e.last_error
    );
    assert_eq!(git(&f.other, &["for-each-ref"]), "");
    assert_eq!(
        git(&f.mine, &["rev-parse", "main"]),
        f.git(&["rev-parse", "main"])
    );

    // One that was there when the route was read is used. git takes its commits for known.
    let f = Fixture::new();
    f.git(&["push", "-q", text(&f.other), "main~1:refs/heads/main"]);
    to_other(&f);
    let mut e = f.engine();
    assert!(
        e.fast_forward_branch("new", "main", "origin", &f.route()),
        "{}",
        e.last_error
    );
    assert_eq!(
        git(&f.other, &["for-each-ref", "--format=%(refname)"]),
        "refs/heads/main\nrefs/heads/new"
    );
}

/// Go: `TestAPushGuardNeedsACheckedAddress`.
#[test]
fn a_push_guard_needs_a_checked_address() {
    let f = Fixture::new();
    let dir = text(&f.repo);
    assert!(PushGuard::new(dir, "", &Route::default()).is_err());
    assert!(PushGuard::new("", "", &f.route()).is_err());
}

/// No Go test: the route holds the addresses as git has them, which may have a password.
#[test]
fn a_route_does_not_show_the_addresses_git_has() {
    let f = Fixture::new();
    let url = "https://me:hunter2@example.invalid/x.git";
    f.git(&["remote", "set-url", "origin", url]);
    let route = f.route();
    assert_eq!(route.checked.push_to, [url]);
    assert!(!format!("{route:?}").contains("hunter2"), "{route:?}");
}
