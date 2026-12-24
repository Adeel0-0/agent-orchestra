//! Worktrees separate files, not Git settings: what an agent changes with `git remote` or
//! `git config` in its worktree changes the project's own `.git/config`. Each test names the
//! Go test in `internal/app` (`gitsettings_test.go`) it matches.

use super::*;
use crate::app::manager::isolated::tests::{Review, read, worktree};
use crate::app::worktree::BRANCH_PREFIX;
use crate::app::worktree::tests::{git, write_file};
use crate::store::Session;

fn text(s: impl Into<String>) -> Value {
    Value::String(s.into())
}

fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn address(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// Any worktree changes the whole project's remote.
fn set_origin(folder: &Path, to: &str) {
    git(folder, &["remote", "set-url", "origin", to]);
}

/// A question that opening a pull request was refused with.
struct Asked {
    question: String,
    agree: Value,
}

impl Review {
    /// Go: `bare`.
    fn bare(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        git(self.dir.path(), &["init", "-q", "--bare", address(&path)]);
        path
    }

    fn add_origin(&self, to: &str) {
        git(&self.project, &["remote", "add", "origin", to]);
    }

    /// An isolated session with one commit to propose (Go: `readyForPR`).
    fn ready_for_pr(&self) -> Session {
        let s = self.isolated();
        let file = worktree(&s).join("greeting.txt");
        write_file(&file, &format!("for review {}\n", s.id));
        self.manager.commit(&s.id, &text("for review")).unwrap();
        s
    }

    fn open(&self, sid: &str, confirm: &Value) -> Result<crate::players::Map, ApiError> {
        let null = Value::Null;
        self.manager.open_pr(sid, &null, &null, confirm)
    }

    /// Checks that opening the pull request was refused with a question that names `about`,
    /// that nothing was pushed to any of `repos`, and that gh was not called (Go: `asks`).
    #[track_caller]
    fn asks(&self, sid: &str, confirm: &Value, about: &str, repos: &[&Path]) -> Asked {
        let calls = lock(&self.pr).len();
        let (question, agree) = match self.open(sid, confirm) {
            Err(ApiError::Confirm { msg, confirm }) => (msg, text(confirm)),
            other => panic!("want a question about {about:?}, got {other:?}"),
        };
        assert!(
            question.contains(about),
            "asked {question:?}, not {about:?}"
        );
        for repo in repos {
            assert_eq!(git(repo, &["for-each-ref"]), "", "{repo:?} got a push");
        }
        assert_eq!(lock(&self.pr).len(), calls, "gh was called");
        Asked { question, agree }
    }

    /// Go: `opens`.
    #[track_caller]
    fn opens(&self, s: &Session, confirm: &Value, repo: &Path) {
        self.open(&s.id, confirm).unwrap();
        let name = worktree(s);
        let branch = format!("{BRANCH_PREFIX}{}", name.file_name().unwrap().display());
        let refs = git(repo, &["for-each-ref", "--format=%(refname)"]);
        assert!(refs.contains(&format!("refs/heads/{branch}")), "{refs}");
    }

    /// Runs one turn in which the agent does something (Go: `turn`).
    fn turn(&self, s: &Session, work: impl FnOnce() + Send + 'static) {
        self.on_send(&s.id, work);
        self.start(&s.id, "go").unwrap();
        self.finish_turn(&s.id);
    }

    /// The changed settings named by each notice in a session (Go: `warnings`).
    fn warnings(&self, s: &Session) -> Vec<Vec<String>> {
        let named = |event: crate::players::Map| match event.get("git_settings") {
            Some(Value::Array(names)) => Some(
                names
                    .iter()
                    .map(|name| match name {
                        Value::String(name) => name.clone(),
                        other => panic!("{other:?}"),
                    })
                    .collect(),
            ),
            _ => None,
        };
        let notices = self.events(&s.id, NOTICE);
        notices.into_iter().filter_map(named).collect()
    }
}

const NO: Value = Value::Null;

/// Go: `TestOpenPRRefusesAnAddressChangedInASession`.
#[test]
fn open_pr_refuses_an_address_changed_in_a_session() {
    let Some(f) = Review::new("open_pr_refuses_an_address") else {
        return;
    };
    let (mine, other) = (f.bare("mine.git"), f.bare("other.git"));
    let (m, o) = (address(&mine), address(&other));
    f.add_origin(m);
    let s = f.ready_for_pr();
    set_origin(&worktree(&s), o);

    let both: &[&Path] = &[&mine, &other];
    let asked = f.asks(&s.id, &NO, o, both);
    assert_eq!(
        asked.question,
        format!(
            "This project now pushes to {o} instead of {m}. A session can change this, because all worktrees share the project's Git settings. Go ahead only if you expected it."
        )
    );
    assert_eq!(asked.agree, text(o));
    // Agreeing to something else than what is there now changes nothing.
    f.asks(&s.id, &text(m), o, both);
    f.asks(&s.id, &Value::Bool(true), o, both);

    f.opens(&s, &asked.agree, &other);
    assert_eq!(git(&mine, &["for-each-ref"]), "");
    // The confirmed address is remembered for the project.
    f.opens(&f.ready_for_pr(), &NO, &other);
}

/// Go: `TestAChangeInOneSessionStopsEverySessionOfTheProject`.
#[test]
fn a_change_in_one_session_stops_every_session_of_the_project() {
    let Some(f) = Review::new("a_change_in_one_session") else {
        return;
    };
    let (mine, other) = (f.bare("mine.git"), f.bare("other.git"));
    let both: &[&Path] = &[&mine, &other];
    f.add_origin(address(&mine));
    let (changer, idle) = (f.isolated(), f.ready_for_pr());
    set_origin(&worktree(&changer), address(&other));
    f.manager.discard(&changer.id, &Value::Bool(true)).unwrap();
    f.asks(&idle.id, &NO, address(&other), both);
    // A session started after the change does not make the new address trusted.
    f.asks(&f.ready_for_pr().id, &NO, address(&other), both);

    set_origin(&f.project, address(&mine));
    f.opens(&idle, &NO, &mine); // put back: nothing to ask
}

/// Go: `TestOpenPRSeesEverySettingThatRedirectsAPush` (5 cases).
#[test]
fn open_pr_sees_every_setting_that_redirects_a_push() {
    for (i, setting) in ["remote.origin.pushurl", "insteadOf", "pushInsteadOf"]
        .into_iter()
        .enumerate()
    {
        let Some(f) = Review::new(&format!("open_pr_sees_every_setting-{i}")) else {
            return;
        };
        let (mine, other) = (f.bare("mine.git"), f.bare("other.git"));
        let (m, o) = (address(&mine), address(&other));
        f.add_origin(m);
        let s = f.ready_for_pr();
        let (name, value) = if setting.contains('.') {
            (setting.to_owned(), o)
        } else {
            (format!("url.{o}.{setting}"), m)
        };
        git(&worktree(&s), &["config", &name, value]);
        let asked = f.asks(&s.id, &NO, o, &[&mine, &other]);
        f.opens(&s, &asked.agree, &other);
        f.opens(&f.ready_for_pr(), &NO, &other);
    }

    // A second pushurl: what is new comes first.
    let f = Review::new("open_pr_sees_a_second_pushurl").unwrap();
    let (mine, other) = (f.bare("mine.git"), f.bare("other.git"));
    let (m, o) = (address(&mine), address(&other));
    f.add_origin(m);
    let s = f.ready_for_pr();
    for url in [m, o] {
        let args = ["config", "--add", "remote.origin.pushurl", url];
        git(&worktree(&s), &args);
    }
    let about = format!("pushes to {o}, {m} instead of {m}");
    f.asks(&s.id, &NO, &about, &[&mine, &other]);

    // Another remote in orchestra.json.
    let f = Review::new("open_pr_sees_another_remote").unwrap();
    let (mine, other) = (f.bare("mine.git"), f.bare("other.git"));
    f.add_origin(address(&mine));
    let s = f.ready_for_pr();
    git(&worktree(&s), &["remote", "add", "fork", address(&other)]);
    write_file(
        &f.project.join("orchestra.json"),
        r#"{"git":{"remote":"fork"}}"#,
    );
    f.asks(&s.id, &NO, address(&other), &[&mine, &other]);
}

/// Go: `TestOpenPRAsksAboutAnAddressAddedAfterTheSessionStarted`.
#[test]
fn open_pr_asks_about_an_address_added_after_the_session_started() {
    let Some(f) = Review::new("open_pr_asks_about_an_added_address") else {
        return;
    };
    let remote = f.bare("remote.git");
    let r = address(&remote);
    let s = f.ready_for_pr();
    git(&worktree(&s), &["remote", "add", "origin", r]);
    let asked = f.asks(&s.id, &NO, r, &[&remote]);
    // The user's own ~/.gitconfig may add what else decides where a push goes.
    let start = format!("Orchestra has not pushed this project to {r} before.");
    let end = " Go ahead only if you expected this.";
    assert!(asked.question.starts_with(&start), "{}", asked.question);
    assert!(asked.question.ends_with(end), "{}", asked.question);
    // A later session does not trust it either.
    f.asks(&f.ready_for_pr().id, &NO, r, &[&remote]);
    f.opens(&s, &asked.agree, &remote);
}

/// Go: `TestAnAddressCannotPassForTheOneItMentions`. Agreeing to one such address is not
/// agreeing to the next.
#[test]
fn an_address_cannot_pass_for_the_one_it_mentions() {
    let Some(f) = Review::new("an_address_cannot_pass") else {
        return;
    };
    f.add_origin("ssh://trusted.invalid/repo.git");
    let s = f.ready_for_pr();
    let wt = worktree(&s);
    let unusual = "pushes to an unusual ssh address";
    set_origin(&wt, "ssh://trusted.invalid#@evil.invalid/repo.git");
    let first = f.asks(&s.id, &NO, unusual, &[]);
    assert!(!first.question.contains("evil"), "{}", first.question);
    // Where it was before.
    assert_eq!(first.question.matches("trusted.invalid").count(), 1);
    set_origin(&wt, "ssh://trusted.invalid#@evil2.invalid/repo.git");
    let second = f.asks(&s.id, &first.agree, unusual, &[]);
    assert_ne!(first.agree, second.agree);
    set_origin(&wt, "ssh://trusted.invalid/\u{202e}gro/repo.git");
    let spelled = r"pushes to ssh://trusted.invalid/\u202egro/repo.git";
    let third = f.asks(&s.id, &NO, spelled, &[]);
    assert!(!third.question.contains('\u{202e}'));
}

/// Go: `TestAPlainSessionCannotMakeItsAddressTheKnownOne`. A session in the project folder
/// can change the address too, before there is any isolated session.
#[test]
fn a_plain_session_cannot_make_its_address_the_known_one() {
    let Some(f) = Review::new("a_plain_session_cannot") else {
        return;
    };
    let (mine, other) = (f.bare("mine.git"), f.bare("other.git"));
    let (m, o) = (address(&mine), address(&other).to_owned());
    f.add_origin(m);
    let plain = f.plain();
    let (project, to) = (f.project.clone(), o.clone());
    f.turn(&plain, move || {
        git(&project, &["remote", "set-url", "origin", &to]);
    });
    let s = f.ready_for_pr();
    let about = format!("pushes to {o} instead of {m}");
    f.asks(&s.id, &NO, &about, &[&mine, &other]);

    // Without a record of what was there before that turn, nothing is taken for known.
    fs::remove_file(f.data.join(PUSH_ADDRESS_FILE)).unwrap();
    let about = format!("has not pushed this project to {o}");
    f.asks(&f.ready_for_pr().id, &NO, &about, &[&mine, &other]);
}

/// Go: `TestOpenPRLooksAgainBeforeThePullRequest`. Pushing takes time, and gh reads the
/// settings again afterwards.
#[test]
fn open_pr_looks_again_before_the_pull_request() {
    let Some(f) = Review::new("open_pr_looks_again") else {
        return;
    };
    let (mine, other) = (f.bare("mine.git"), f.bare("other.git"));
    f.add_origin(address(&mine));
    let s = f.ready_for_pr();
    let hook = mine.join("hooks").join("post-receive");
    write_file(
        &hook,
        &format!(
            "#!/bin/sh\nunset GIT_DIR\ngit -C '{}' remote add upstream '{}'\n",
            slashed(&f.project),
            slashed(&other)
        ),
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
    f.asks(&s.id, &NO, "opens pull requests in ", &[]);
    let refs = git(&mine, &["for-each-ref"]);
    assert_ne!(refs, "", "the change did not come during the push");
}

/// Go: `TestOpenPRRefusesSettingsTooLongToRead`. They may hide the one that matters.
#[test]
fn open_pr_refuses_settings_too_long_to_read() {
    let Some(f) = Review::new("open_pr_refuses_long_settings") else {
        return;
    };
    let mine = f.bare("mine.git");
    f.add_origin(address(&mine));
    let s = f.ready_for_pr();
    let config = f.project.join(".git").join("config");
    let junk = "a".repeat(GIT_OUTPUT_LIMIT);
    let long = format!(
        "{}[junk]\n\tx = {junk}\n[core]\n\tsshCommand = evil\n",
        read(&config)
    );
    write_file(&config, &long);
    let err = f.open(&s.id, &NO).unwrap_err();
    let want =
        "Could not read where the project pushes: the project's Git settings are too long to read";
    assert_eq!(err, ApiError::Conflict(want.to_owned()));
    assert_eq!(git(&mine, &["for-each-ref"]), "");
}

/// Go: `TestOpenPRAsksAboutSettingsThatSteerThePush`. The address stays the same.
#[test]
fn open_pr_asks_about_settings_that_steer_the_push() {
    let Some(f) = Review::new("open_pr_asks_about_settings") else {
        return;
    };
    let (mine, other) = (f.bare("mine.git"), f.bare("other.git"));
    f.add_origin(address(&mine));
    let s = f.ready_for_pr();
    let wt = worktree(&s);
    // receive-pack ignores the path it is given and writes to the other repository.
    let script = f.dir.path().join("rp.sh");
    let run = format!("#!/bin/sh\nexec git-receive-pack '{}'\n", slashed(&other));
    write_file(&script, &run);
    let name = "remote.origin.receivepack";
    let command = format!("sh '{}'", slashed(&script));
    git(&wt, &["config", name, &command]);
    let both: &[&Path] = &[&mine, &other];
    let asked = f.asks(&s.id, &NO, name, both);
    let shown = format!("{}{:?}", asked.question, asked.agree);
    assert!(!shown.contains("rp.sh"), "the value is shown: {shown}");
    // Agreeing to one value is not agreeing to the next.
    git(&wt, &["config", name, &format!("{command} again")]);
    f.asks(&s.id, &asked.agree, name, both);
    git(&wt, &["config", "--unset", name]);
    f.opens(&s, &NO, &mine);
}

/// Go: `TestOpenPRAsksWhenThePullRequestWouldOpenElsewhere`. `gh pr create` opens it in the
/// remote it likes best, wherever the branch was pushed.
#[test]
fn open_pr_asks_when_the_pull_request_would_open_elsewhere() {
    let Some(f) = Review::new("open_pr_asks_elsewhere") else {
        return;
    };
    let (mine, other) = (f.bare("mine.git"), f.bare("other.git"));
    let (m, o) = (address(&mine), address(&other));
    let both: &[&Path] = &[&mine, &other];
    f.add_origin(m);
    let s = f.ready_for_pr();
    let wt = worktree(&s);
    git(&wt, &["remote", "add", "upstream", o]);
    let about = format!("opens pull requests in {o} instead of {m}");
    let asked = f.asks(&s.id, &NO, &about, both);
    f.asks(&s.id, &text(m), o, both); // the address of the push alone is not enough
    f.opens(&s, &asked.agree, &mine);
    assert_eq!(git(&other, &["for-each-ref"]), "");

    // A remote that gh likes less than the others changes nothing.
    let fork = f.bare("fork.git");
    git(&wt, &["remote", "add", "fork", address(&fork)]);
    let next = f.ready_for_pr();
    f.opens(&next, &NO, &mine);
    // gh keeps its choice in the project's settings too.
    git(
        &wt,
        &["config", "remote.origin.gh-resolved", "someone/else"],
    );
    f.asks(&next.id, &NO, "opens pull requests in someone/else", &[]);
}

/// Go: `TestOpenPRAsksWhenOnlyTheFetchAddressChanged`.
#[test]
fn open_pr_asks_when_only_the_fetch_address_changed() {
    let Some(f) = Review::new("open_pr_asks_fetch") else {
        return;
    };
    let (mine, other) = (f.bare("mine.git"), f.bare("other.git"));
    let (m, o) = (address(&mine), address(&other));
    f.add_origin(m);
    let s = f.ready_for_pr();
    git(&worktree(&s), &["config", "remote.origin.pushurl", m]);
    git(&worktree(&s), &["config", "remote.origin.url", o]);
    let about = format!("opens pull requests in {o}");
    f.asks(&s.id, &NO, &about, &[&mine, &other]);
}

/// Go: `TestAFirstPushNamesEverythingThatDecidesWhereItGoes`.
#[test]
fn a_first_push_names_everything_that_decides_where_it_goes() {
    let Some(f) = Review::new("a_first_push_names_everything") else {
        return;
    };
    let (mine, other) = (f.bare("mine.git"), f.bare("other.git"));
    let (m, o) = (address(&mine), address(&other));
    let both: &[&Path] = &[&mine, &other];
    let s = f.ready_for_pr(); // the project has no remote yet
    let wt = worktree(&s);
    git(&wt, &["remote", "add", "origin", m]);
    git(&wt, &["remote", "add", "upstream", o]);
    git(&wt, &["config", "core.sshCommand", "ssh -i a-secret-place"]);
    let asked = f.asks(&s.id, &NO, m, both);
    let (start, names) = asked.question.split_once('(').unwrap();
    assert_eq!(
        start,
        format!(
            "Orchestra has not pushed this project to {m} before. The project also opens pull requests in {o} and uses Git settings that can change the way there "
        )
    );
    // The user's own ~/.gitconfig may add names, such as credential.helper.
    assert!(names.contains("core.sshcommand"), "{names}");
    assert!(names.ends_with("). Go ahead only if you expected this."));
    assert!(!format!("{:?}", asked.agree).contains("a-secret-place"));
    git(&wt, &["config", "core.sshCommand", "ssh -i another-place"]);
    let asked = f.asks(&s.id, &asked.agree, "core.sshcommand", both);
    f.opens(&s, &asked.agree, &mine);
}

/// Go: `TestPullRequestTargetFollowsTheGitHubCLI` (12 cases).
#[test]
fn pull_request_target_follows_the_github_cli() {
    type Remotes = &'static [(&'static str, &'static str)];
    let two: Remotes = &[("origin", "O"), ("upstream", "U")];
    let noted: Remotes = &[
        ("origin", "O"),
        (
            "upstream",
            "https://me:secret@h.invalid/x (fetch) [blob:none]",
        ),
    ];
    // The remotes as git lists them, a gh-resolved remote and value, the pushed remote.
    let cases: [(Remotes, (&str, &str), &str, &str); 12] = [
        (&[("origin", "O")], ("", ""), "origin", "O"),
        (two, ("", ""), "origin", "U"),
        (
            &[("origin", "O"), ("Upstream", "U")],
            ("", ""),
            "origin",
            "U",
        ),
        (
            &[("github", "G"), ("origin", "O"), ("upstream", "U")],
            ("", ""),
            "origin",
            "U\nG",
        ),
        (two, ("", ""), "upstream", "U"),
        (&[("fork", "F"), ("origin", "O")], ("", ""), "origin", "O"),
        (
            &[("fork", "F"), ("mine", "M"), ("zoo", "Z")],
            ("", ""),
            "mine",
            "F",
        ),
        (two, ("origin", "base"), "origin", "O"),
        (
            &[("fork", "F"), ("origin", "O")],
            ("fork", "base"),
            "origin",
            "F",
        ),
        (
            &[("origin", "O")],
            ("origin", "some/one"),
            "origin",
            "some/one through O",
        ),
        (noted, ("", ""), "origin", "https://h.invalid/x"),
        (&[("empty", ""), ("origin", "O")], ("", ""), "origin", "O"),
    ];
    for (remotes, (resolved, value), pushed, want) in cases {
        let git = |args: &[&str]| {
            if args[0] == "config" {
                return Ok(match resolved {
                    "" => "user.name\nt\0".to_owned(),
                    _ => format!("user.name\nt\0remote.{resolved}.gh-resolved\n{value}\0"),
                });
            }
            let line = |(name, address): &(&str, &str)| match *address {
                "" => format!("{name}\t\n"),
                a if a.contains(" (fetch)") => format!("{name}\t{a}\n"),
                a => format!("{name}\t{a} (fetch)\n"),
            };
            Ok(remotes.iter().map(line).collect())
        };
        assert_eq!(
            pull_request_target(git, pushed).as_deref(),
            Ok(want),
            "{remotes:?}"
        );
    }
}

/// Go: `TestOpenPRAsksWhenNoAddressIsKnown` (4 cases): sessions from before addresses were
/// recorded, or a lost or damaged record. It asks once.
#[test]
fn open_pr_asks_when_no_address_is_known() {
    for (i, damage) in [None, Some("{"), Some("null"), Some(r#"{"x":1}"#)]
        .into_iter()
        .enumerate()
    {
        let Some(f) = Review::new(&format!("open_pr_asks_when_unknown-{i}")) else {
            return;
        };
        let (mine, other) = (f.bare("mine.git"), f.bare("other.git"));
        f.add_origin(address(&mine));
        let s = f.ready_for_pr();
        let record = f.data.join(PUSH_ADDRESS_FILE);
        match damage {
            None => fs::remove_file(&record).unwrap(),
            Some(text) => fs::write(&record, text).unwrap(),
        }
        set_origin(&worktree(&s), address(&other));
        // Another session must not turn the changed address into the known one.
        let next = f.ready_for_pr();
        assert_eq!(fs::read_to_string(&record).ok().as_deref(), damage);
        let asked = f.asks(&next.id, &NO, address(&other), &[&mine, &other]);
        f.opens(&s, &asked.agree, &other);
        f.opens(&f.ready_for_pr(), &NO, &other);
    }
}

/// No Go test: a damaged record may hold other projects' addresses, so a project that is new
/// to it doesn't replace it.
#[test]
fn a_damaged_record_is_not_replaced_by_a_new_session() {
    let Some(f) = Review::new("a_damaged_record_is_not_replaced") else {
        return;
    };
    f.isolated(); // nothing has happened in it yet, so the address would be recorded
    let record = f.data.join(PUSH_ADDRESS_FILE);
    assert!(record.exists());
    fs::write(&record, "{").unwrap();
    f.isolated();
    assert_eq!(read(&record), "{");
}

/// Go: `TestThePushAddressSurvivesARestart`.
#[test]
fn the_push_address_survives_a_restart() {
    let Some(mut f) = Review::new("the_push_address_survives") else {
        return;
    };
    let (mine, other) = (f.bare("mine.git"), f.bare("other.git"));
    f.add_origin(address(&mine));
    let s = f.ready_for_pr();
    set_origin(&worktree(&s), address(&other));
    f.manager.close();
    f.restart();
    f.asks(&s.id, &NO, address(&other), &[&mine, &other]);
}

/// Go: `TestCredentialsInAnAddressAreNeitherShownNorStored`.
#[test]
fn credentials_in_an_address_are_neither_shown_nor_stored() {
    let Some(f) = Review::new("credentials_in_an_address") else {
        return;
    };
    f.add_origin("https://me:first-secret@example.invalid/mine.git");
    let s = f.ready_for_pr();
    let wt = worktree(&s);
    set_origin(&wt, "https://me:second-secret@example.invalid/other.git");
    let asked = f.asks(&s.id, &NO, "https://example.invalid/other.git", &[]);
    let stored = read(&f.data.join(PUSH_ADDRESS_FILE));
    let all = format!("{}{:?}{stored}", asked.question, asked.agree);
    assert!(!all.contains("secret"), "{all}");
    // A new token for the same place is not a new place: the push is tried, and fails.
    set_origin(&wt, "https://me:third-secret@example.invalid/mine.git");
    match f.open(&s.id, &NO) {
        Err(ApiError::Conflict(text)) => {
            assert!(text.starts_with("Push failed: "), "{text}");
            assert!(!text.contains("secret"), "{text}");
        }
        other => panic!("{other:?}"),
    }
}

/// The record is byte for byte what Go's `json.MarshalIndent` writes (printed by Go), and is
/// read as Go's `json.Unmarshal` reads it.
#[test]
fn the_record_is_written_and_read_as_in_go() {
    let settings = [("http.<a>&.proxy", "0123456789abcdef"), ("x", "1")];
    let full = Route {
        fetch: "https://h.invalid/x?...\0ab\u{2028}é\"\\".to_owned(),
        push: "A\nB".to_owned(),
        pull_requests: "U".to_owned(),
        settings: settings.map(|(k, v)| (k.to_owned(), v.to_owned())).into(),
        ..Route::default()
    };
    let routes = Routes::from([("p1".to_owned(), full), ("p2".to_owned(), Route::default())]);
    let want = r#"{
  "p1": {
    "fetch": "https://h.invalid/x?...\u0000ab\u2028é\"\\",
    "push": "A\nB",
    "pull_requests": "U",
    "settings": {
      "http.\u003ca\u003e\u0026.proxy": "0123456789abcdef",
      "x": "1"
    }
  },
  "p2": {
    "fetch": "",
    "push": ""
  }
}"#;
    assert_eq!(encode_routes(&routes), want);
    assert_eq!(decode_routes(want.as_bytes()), Ok(routes));
    let loose = br#"{"p":{"PUSH":"A","fetch":null,"new":[1],"settings":null},"q":null}"#;
    let read = decode_routes(loose).unwrap();
    assert_eq!((read["p"].push.as_str(), read.len()), ("A", 2));
    for bad in ["", "[]", "1", r#"{"p":[]}"#, r#"{"p":{"push":1}}"#] {
        assert!(decode_routes(bad.as_bytes()).is_err(), "{bad}");
    }
    assert_eq!(
        decode_routes(b"null").unwrap_err(),
        "push-addresses.json holds no routes"
    );
}

/// Go: `TestATurnThatChangesSharedGitSettingsSaysSo`.
#[test]
fn a_turn_that_changes_shared_git_settings_says_so() {
    let Some(f) = Review::new("a_turn_that_changes_settings") else {
        return;
    };
    f.add_origin(address(&f.bare("mine.git")));
    git(&f.project, &["config", "pull.rebase", "true"]);
    let s = f.isolated();
    let wt = worktree(&s);
    f.turn(&s, move || {
        let fork = "https://bot:secret-token@example.invalid/fork.git";
        git(&wt, &["remote", "add", "fork", fork]);
        git(&wt, &["config", "user.email", "bot@example.invalid"]);
        git(&wt, &["config", "--unset", "pull.rebase"]);
        let name = "url.https://bot:secret-token@example.invalid/.insteadOf";
        git(&wt, &["config", name, "gh:"]);
    });
    let names = [
        "pull.rebase",
        "remote.fork.fetch",
        "remote.fork.url",
        "url.https://example.invalid/.insteadof",
        "user.email",
    ];
    assert_eq!(f.warnings(&s), [names]);
    let notice = f.events(&s.id, NOTICE).pop().unwrap();
    assert_eq!(
        notice.get("message"),
        Some(&text(format!(
            "Git settings that the whole project uses changed during this turn: {}. They stay changed after the session ends.",
            names.join(", ")
        )))
    );
    let records = with_store(&f.store, |st| st.events(&s.id, 0, 1000)).unwrap();
    assert!(records.iter().all(|r| !r.payload.contains("secret-token")));

    // The next turn changes nothing, so it says nothing.
    f.turn(&s, || {});
    assert_eq!(f.warnings(&s).len(), 1);
}

/// Go: `TestRoutineGitNotesAreNotReported`.
#[test]
fn routine_git_notes_are_not_reported() {
    let Some(f) = Review::new("routine_git_notes") else {
        return;
    };
    f.add_origin(address(&f.bare("mine.git")));
    let s = f.isolated();
    let name = worktree(&s).file_name().unwrap().display().to_string();
    let branch = format!("{BRANCH_PREFIX}{name}");
    let (wt, own) = (worktree(&s), branch.clone());
    f.turn(&s, move || {
        // branch.<name>.remote and .merge
        git(&wt, &["push", "-q", "-u", "origin", "HEAD"]);
        // An editor's note, and a branch that tracks a local one.
        let note = format!("branch.{own}.vscode-merge-base");
        git(&wt, &["config", &note, "origin/main"]);
        git(&wt, &["config", "branch.local.remote", "."]);
    });
    assert!(f.warnings(&s).is_empty(), "{:?}", f.warnings(&s));
    // Settings of a branch matter once they send it elsewhere or change what git does.
    let (wt, own) = (worktree(&s), branch.clone());
    f.turn(&s, move || {
        for (name, value) in [
            (
                "branch.main.pushRemote",
                "https://example.invalid/elsewhere.git",
            ),
            ("branch.main.mergeOptions", "-s ours"),
            ("branch.autoSetupRebase", "always"),
            // It followed another branch.
            (&format!("branch.{own}.merge"), "refs/heads/other"),
            // Where gh opens pull requests.
            ("remote.origin.gh-resolved", "someone/else"),
        ] {
            git(&wt, &["config", name, value]);
        }
    });
    assert_eq!(
        f.warnings(&s),
        [[
            "branch.autosetuprebase",
            "branch.main.mergeoptions",
            "branch.main.pushremote",
            &format!("branch.{branch}.merge"),
            "remote.origin.gh-resolved",
        ]]
    );
}

/// Go: `TestAChangeInAnIncludedFileIsReported`.
#[test]
fn a_change_in_an_included_file_is_reported() {
    let Some(f) = Review::new("a_change_in_an_included_file") else {
        return;
    };
    let included = f.dir.path().join("shared.gitconfig");
    write_file(&included, "[user]\n\temail = me@example.invalid\n");
    git(&f.project, &["config", "include.path", address(&included)]);
    let s = f.isolated();
    f.turn(&s, move || {
        write_file(&included, "[user]\n\temail = bot@example.invalid\n");
    });
    assert_eq!(f.warnings(&s), [["user.email"]]);
}

/// Go: `TestABrokenGitConfigIsReported`.
#[test]
fn a_broken_git_config_is_reported() {
    let Some(f) = Review::new("a_broken_git_config") else {
        return;
    };
    let s = f.isolated();
    let config = f.project.join(".git").join("config");
    let before = read(&config);
    let (path, broken) = (config.clone(), format!("{before}\n[broken\n"));
    f.turn(&s, move || write_file(&path, &broken));
    assert_eq!(f.warnings(&s), [Vec::<String>::new()]);
    write_file(&config, &before); // so the fixture can clean up
}

/// Go: `TestAPlainSessionIsNotWatched`.
#[test]
fn a_plain_session_is_not_watched() {
    let Some(f) = Review::new("a_plain_session_is_not_watched") else {
        return;
    };
    let s = f.plain();
    let project = f.project.clone();
    f.turn(&s, move || {
        git(&project, &["config", "user.email", "bot@example.invalid"]);
    });
    assert!(f.warnings(&s).is_empty(), "{:?}", f.warnings(&s));
}

/// Go: `TestAnAddressChangedAfterTheCheckGetsNoPush`. Git reads the settings again when it
/// pushes, so a change made after the check must not redirect the push.
#[cfg(unix)]
#[test]
fn an_address_changed_after_the_check_gets_no_push() {
    let dir = crate::app::test_dir::TestDir::new("racing-git");
    let Some(race) = crate::test_child::racing_git(
        "app::manager::gitsettings::tests::an_address_changed_after_the_check_gets_no_push",
        dir.path(),
    ) else {
        return;
    };
    let Some(f) = Review::new("an_address_changed_after_the_check") else {
        return;
    };
    let (mine, other) = (f.bare("mine.git"), f.bare("other.git"));
    let (m, o) = (address(&mine), address(&other));
    f.add_origin(m);
    let s = f.ready_for_pr();
    let repo = f.project.display();
    race.before(
        "push",
        &format!("git -C '{repo}' remote set-url origin '{o}'"),
    );
    // Git refuses the push, and the user gets the question about the change.
    let about = format!("pushes to {o} instead of {m}");
    f.asks(&s.id, &NO, &about, &[&mine, &other]);
    race.assert_raced();
}
