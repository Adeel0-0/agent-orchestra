//! Isolated sessions, ported from Go's `internal/app/review_test.go`. Each test names
//! the Go test it matches.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::app::errors::ApiError;
use crate::app::gitread::decode_replace;
use crate::app::gitread::tests::have_git;
use crate::app::hub::{Hub, SharedStore};
use crate::app::manager::tests::{ControlledPlayer, Shared};
use crate::app::manager::{Factory, Manager, lock, with_store, within};
use crate::app::test_dir::TestDir;
use crate::app::worktree::tests::{git, git_project, write_file};
use crate::gojson::Value;
use crate::players::{Event, Map, Player, TURN_COMPLETED};
use crate::store::{NewSession, Session, Store};

/// Go's `reviewFixture`: a real git project with a store and a manager whose factory
/// hands every session its own controlled player.
pub(in crate::app::manager) struct Review {
    pub(in crate::app::manager) project: PathBuf,
    pub(in crate::app::manager) data: PathBuf,
    pub(in crate::app::manager) store: SharedStore,
    pub(in crate::app::manager) manager: Arc<Manager>,
    pub(in crate::app::manager) pid: String,
    players: Arc<Mutex<HashMap<String, Arc<ControlledPlayer>>>>,
    /// Recorded `gh` argument lists.
    pub(in crate::app::manager) pr: Arc<Mutex<Vec<Vec<String>>>>,
    pub(in crate::app::manager) dir: TestDir,
}

impl Review {
    pub(in crate::app::manager) fn new(name: &str) -> Option<Self> {
        Self::with(name, |_| {})
    }

    /// A fixture whose manager `edit` changed, for example its Verify runner.
    pub(in crate::app::manager) fn with(
        name: &str,
        edit: impl FnOnce(&mut Manager),
    ) -> Option<Self> {
        if !have_git(name) {
            return None;
        }
        let dir = TestDir::new(&format!("isolated-{name}"));
        let project = git_project(dir.path());
        let data = dir.path().join("data");
        let mut store = Store::open(&data).unwrap();
        let path = Value::String(project.to_string_lossy().into_owned());
        let pid = store.add_project(&path).unwrap().id;
        let store: SharedStore = Arc::new(Mutex::new(Some(store)));
        let mut f = Self {
            project,
            data,
            manager: Arc::new(Manager::new(
                Arc::clone(&store),
                Arc::new(Hub::new()),
                None,
                None,
            )),
            store,
            pid,
            players: Arc::default(),
            pr: Arc::default(),
            dir,
        };
        f.manager = f.new_manager(edit);
        Some(f)
    }

    fn new_manager(&self, edit: impl FnOnce(&mut Manager)) -> Arc<Manager> {
        let handed = Arc::clone(&self.players);
        let factory: Factory = Arc::new(move |s: &Session, _cwd: &str| {
            let p = Arc::clone(
                lock(&handed)
                    .entry(s.id.clone())
                    .or_insert_with(ControlledPlayer::new),
            );
            let p: Box<dyn Player> = Box::new(Shared(p));
            Ok(p)
        });
        let mut manager = Manager::new(
            Arc::clone(&self.store),
            Arc::new(Hub::new()),
            Some(factory),
            None,
        );
        let pr = Arc::clone(&self.pr);
        manager.pr_command = Arc::new(move |_cwd, args| {
            lock(&pr).push(args.iter().map(|&a| a.to_owned()).collect());
            Ok("https://github.com/example/repo/pull/7\n".to_owned())
        });
        edit(&mut manager);
        Arc::new(manager)
    }

    /// Go's `restartManager`: reopens the store in `data` and a manager as a new server
    /// would, with the real Verify runner. The old one can save nothing more.
    pub(in crate::app::manager) fn restart_in(&mut self, data: PathBuf) {
        lock(&self.store).take().unwrap().close().unwrap();
        self.store = Arc::new(Mutex::new(Some(crate::store::tests::open_store(&data))));
        self.data = data;
        self.manager = self.new_manager(|_| {});
    }

    pub(in crate::app::manager) fn restart(&mut self) {
        self.restart_in(self.data.clone());
    }

    pub(in crate::app::manager) fn sql(&self, sql: &str) {
        let store = lock(&self.store);
        let conn = store.as_ref().unwrap().connection();
        conn.execute_batch(sql).unwrap();
    }

    /// A session that works in the project folder itself.
    pub(in crate::app::manager) fn plain(&self) -> Session {
        let (player, mode) = (
            Value::String("codex".to_owned()),
            Value::String("edit".to_owned()),
        );
        let new = NewSession {
            player: &player,
            model: &Value::Null,
            effort: &Value::Null,
            permission: &mode,
            title: &Value::Null,
        };
        with_store(&self.store, |s| s.create_session(&self.pid, &new, None)).unwrap()
    }

    /// The session's events of one kind, oldest first.
    pub(in crate::app::manager) fn events(&self, sid: &str, kind: &str) -> Vec<Map> {
        let records = with_store(&self.store, |s| s.events(sid, 0, 1000)).unwrap();
        records
            .iter()
            .filter(|r| r.kind == kind)
            .map(|r| {
                let payload = crate::gojson::decode(r.payload.as_bytes()).unwrap();
                payload.into_object().unwrap()
            })
            .collect()
    }

    pub(in crate::app::manager) fn blocked(&self, sid: &str) -> bool {
        with_store(&self.store, |s| s.blocked(sid)).unwrap()
    }

    pub(in crate::app::manager) fn wait_jobs(&self) {
        let limit = Duration::from_secs(60);
        assert!(self.manager.wait_jobs(limit), "Verify is still running");
    }

    /// Go's `f.isolated`.
    pub(in crate::app::manager) fn isolated(&self) -> Session {
        let head = git(&self.project, &["rev-parse", "HEAD"]);
        self.create(&Value::String("codex".to_owned()), &head)
            .unwrap()
    }

    fn create(&self, player: &Value, base: &str) -> Result<Session, ApiError> {
        let mode = Value::String("edit".to_owned());
        let new = NewSession {
            player,
            model: &Value::Null,
            effort: &Value::Null,
            permission: &mode,
            title: &Value::Null,
        };
        self.manager.create_isolated_session(&self.pid, &new, base)
    }

    pub(in crate::app::manager) fn player(&self, sid: &str) -> Arc<ControlledPlayer> {
        Arc::clone(lock(&self.players).get(sid).unwrap())
    }

    pub(in crate::app::manager) fn start(&self, sid: &str, prompt: &str) -> Result<(), ApiError> {
        self.manager
            .start(sid, &Value::String(prompt.to_owned()), &[])
    }

    pub(in crate::app::manager) fn status(&self, sid: &str) -> String {
        with_store(&self.store, |s| s.session(sid)).unwrap().status
    }

    /// Makes the session's next turn do `work` and end (Go: the player in `f.turn`).
    pub(in crate::app::manager) fn on_send(&self, sid: &str, work: impl FnOnce() + Send + 'static) {
        let mut players = lock(&self.players);
        let player = players
            .entry(sid.to_owned())
            .or_insert_with(ControlledPlayer::new);
        let work = Mutex::new(Some(work));
        player.set_send(Box::new(move |_, _, emit| {
            if let Some(work) = lock(&work).take() {
                work();
            }
            let reason = Value::String("end_turn".to_owned());
            emit(Event::new(
                TURN_COMPLETED,
                Map::from([("stop_reason".to_owned(), reason)]),
            ));
            Ok(())
        }));
    }

    /// Go's `f.finishTurn`.
    pub(in crate::app::manager) fn finish_turn(&self, sid: &str) {
        self.player(sid).proceed.set();
        let until = Instant::now() + Duration::from_secs(5);
        while self.status(sid) != "idle" {
            assert!(
                Instant::now() < until,
                "timed out waiting for the turn to end"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        self.manager.wait(sid);
    }
}

impl Drop for Review {
    fn drop(&mut self) {
        self.manager.close();
        self.manager.wait_jobs(Duration::from_secs(60));
        if let Some(store) = lock(&self.store).take() {
            let _ = store.close();
        }
    }
}

pub(in crate::app::manager) fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

pub(in crate::app::manager) fn worktree(s: &Session) -> PathBuf {
    PathBuf::from(s.worktree.clone().unwrap())
}

/// Go: `TestIsolatedSessionsGetSeparateWorktreesOutsideTheProject`.
#[test]
fn isolated_sessions_get_separate_worktrees_outside_the_project() {
    let Some(f) = Review::new("isolated_sessions_get_separate_worktrees_outside_the_project")
    else {
        return;
    };
    let (a, b) = (f.isolated(), f.isolated());
    assert_ne!(a.worktree, b.worktree);
    let project = f.project.to_string_lossy();
    let root = f.data.join("worktrees");
    for s in [&a, &b] {
        let wt = s.worktree.clone().unwrap();
        assert!(
            !within(&wt, &project),
            "worktree {wt} is inside the project"
        );
        assert!(
            within(&wt, &root.to_string_lossy()),
            "worktree {wt} is not under the data folder"
        );
        let branch = git(Path::new(&wt), &["rev-parse", "--abbrev-ref", "HEAD"]);
        assert!(branch.starts_with("orchestra/"), "branch = {branch}");
        assert_eq!(read(&Path::new(&wt).join("greeting.txt")), "hello\n");
    }
}

/// Go: `TestIsolatedSessionsRunTurnsInParallelWithoutTouchingEachOther`.
#[test]
fn isolated_sessions_run_turns_in_parallel_without_touching_each_other() {
    let Some(f) =
        Review::new("isolated_sessions_run_turns_in_parallel_without_touching_each_other")
    else {
        return;
    };
    let (a, b) = (f.isolated(), f.isolated());
    f.start(&a.id, "edit greeting").unwrap();
    f.start(&b.id, "edit greeting too")
        .unwrap_or_else(|err| panic!("second isolated session was blocked: {err:?}"));
    // Both agents edit the same file in their own folder while both turns run.
    write_file(&worktree(&a).join("greeting.txt"), "hello from a\n");
    write_file(&worktree(&b).join("greeting.txt"), "hello from b\n");
    f.finish_turn(&a.id);
    f.finish_turn(&b.id);
    assert_eq!(read(&worktree(&a).join("greeting.txt")), "hello from a\n");
    assert_eq!(read(&worktree(&b).join("greeting.txt")), "hello from b\n");
    assert_eq!(read(&f.project.join("greeting.txt")), "hello\n");
    // Two turns in the same folder are still blocked.
    f.player(&a.id).proceed.clear();
    f.start(&a.id, "again").unwrap();
    let (player, mode) = (
        Value::String("codex".to_owned()),
        Value::String("edit".to_owned()),
    );
    let plain = with_store(&f.store, |s| {
        let new = NewSession {
            player: &player,
            model: &Value::Null,
            effort: &Value::Null,
            permission: &mode,
            title: &Value::Null,
        };
        s.create_session_in(&f.pid, &new, None, a.worktree.as_deref())
    })
    .unwrap();
    let err = f.start(&plain.id, "same folder").unwrap_err();
    assert!(matches!(err, ApiError::Conflict(_)), "{err:?}");
    f.finish_turn(&a.id);
}

/// Go's `CreateIsolatedSession`: a session the store refuses leaves no worktree or
/// branch behind; an empty base is Go's 400. Measured with Go 1.27.2.
#[test]
fn a_refused_isolated_session_leaves_nothing_behind() {
    let Some(f) = Review::new("a_refused_isolated_session_leaves_nothing_behind") else {
        return;
    };
    let head = git(&f.project, &["rev-parse", "HEAD"]);
    let err = f
        .create(&Value::String("nobody".to_owned()), &head)
        .unwrap_err();
    assert_eq!(err, ApiError::Request("Unknown player".to_owned()));
    let folder = f.data.join("worktrees").join(&f.pid);
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
    assert_eq!(git(&f.project, &["branch", "--list", "orchestra/*"]), "");
    let err = f
        .create(&Value::String("codex".to_owned()), "")
        .unwrap_err();
    assert_eq!(
        err,
        ApiError::Request(
            "Isolated sessions need a git project with at least one commit".to_owned()
        )
    );
}

/// Raw names, as the guard keeps them.
fn raw(names: &[&str]) -> Vec<Vec<u8>> {
    names.iter().map(|n| n.as_bytes().to_vec()).collect()
}

/// The walk's names as text, for comparing.
fn text(walked: &[Vec<u8>]) -> Vec<String> {
    walked.iter().map(|n| decode_replace(n)).collect()
}

/// Go's `walkGuardFolders` on a folder an agent nested very deep: Go's growing stacks
/// read it whole, so the Rust walk must not overflow a thread's fixed stack. The run's
/// coordinator thread has the default 2 MiB stack; this test runs on a 256 KiB one.
#[test]
fn the_guard_walk_reads_a_very_deep_folder() {
    let dir = TestDir::new("guard-deep");
    let cwd = dir.path().to_string_lossy().into_owned();
    let mut deep = dir.path().join("deep");
    for _ in 0..1500 {
        deep.push("d");
    }
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("CLAUDE.md"), "x\n").unwrap();
    let walked = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || super::walk_guard_folders(&cwd, &raw(&["deep/"]), &HashSet::new()))
        .unwrap()
        .join()
        .expect("the walk overflowed its stack")
        .unwrap();
    let bottom = format!("deep{}/CLAUDE.md", "/d".repeat(1500));
    assert_eq!(walked.len(), 1 + 1500 + 1);
    assert_eq!(walked.last(), Some(&bottom.into_bytes()));
}

/// Go's order and limits: each folder's entries sorted by name, depth first, a folder
/// before what it holds; `.git` folders skipped but a `.git` file listed; a link not
/// entered; a path Git reports deleted skipped.
#[test]
fn the_guard_walk_follows_go() {
    let dir = TestDir::new("guard-order");
    let root = dir.path();
    for name in ["b/z.txt", "b/a/y.txt", "b/.git/config", "c/.git", "a.txt"] {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }
    let cwd = root.to_string_lossy().into_owned();
    let deleted: HashSet<Vec<u8>> = raw(&["gone.txt"]).into_iter().collect();
    let walked =
        super::walk_guard_folders(&cwd, &raw(&["gone.txt", "b/", "a.txt", "c"]), &deleted).unwrap();
    assert_eq!(
        text(&walked),
        [
            "gone.txt",
            "b/",
            "a.txt",
            "c",
            "b/a",
            "b/a/y.txt",
            "b/z.txt",
            "c/.git"
        ]
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("b"), root.join("link")).unwrap();
        let walked = super::walk_guard_folders(&cwd, &raw(&["link"]), &deleted).unwrap();
        assert_eq!(text(&walked), ["link"]);
    }
}

/// Go: `TestGuardWalkRefusesPathsItCannotFind`. A listed path missing from disk is
/// skipped only if Git reports it deleted; anything else missing stops the guard, and so
/// does a name holding U+FFFD (on Windows, also a name that isn't UTF-8: Go would look up
/// U+FFFD in place of its bad bytes, a decoy's name).
#[test]
fn the_guard_walk_refuses_paths_it_cannot_find() {
    let dir = TestDir::new("guard-missing");
    let root = dir.path();
    fs::create_dir_all(root.join("real\u{fffd}")).unwrap();
    fs::write(root.join("real\u{fffd}").join("x.txt"), "x").unwrap();
    let cwd = root.to_string_lossy().into_owned();
    let deleted: HashSet<Vec<u8>> = raw(&["gone.txt", "gone\u{fffd}.txt"]).into_iter().collect();
    let walked = super::walk_guard_folders(&cwd, &raw(&["gone.txt"]), &deleted).unwrap();
    assert_eq!(walked.len(), 1, "a deleted file");
    let mut bad = raw(&[
        "missing.txt",
        "gone/",
        "nested",
        "gone\u{fffd}.txt",
        "real\u{fffd}/",
    ]);
    if cfg!(windows) {
        bad.push(b"real\xff/".to_vec());
    }
    for p in bad {
        let err = super::walk_guard_folders(&cwd, std::slice::from_ref(&p), &deleted);
        assert_eq!(
            err.err(),
            Some(ApiError::Request(format!(
                "Could not check {} for agent settings",
                decode_replace(&p)
            ))),
            "{}",
            decode_replace(&p)
        );
    }
}

/// The Unix side of Go's raw names: a folder whose name is not UTF-8 is read under its
/// own bytes and its files are listed as bytes, sorted by bytes; the same name missing
/// and not deleted refuses.
#[cfg(unix)]
#[test]
fn the_guard_walk_reads_names_that_are_not_utf8() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let dir = TestDir::new("guard-raw");
    let folder = dir.path().join(OsStr::from_bytes(b"build\xff"));
    if fs::create_dir(&folder).is_err() {
        eprintln!("skipped: this file system refuses names that aren't UTF-8");
        return;
    }
    if fs::read_dir(dir.path())
        .ok()
        .and_then(|mut it| it.next())
        .and_then(Result::ok)
        .map(|e| e.file_name().as_bytes().to_vec())
        != Some(b"build\xff".to_vec())
    {
        eprintln!("skipped: this file system changes names that aren't UTF-8");
        return;
    }
    fs::write(folder.join("CLAUDE.md"), "x").unwrap();
    fs::write(folder.join(OsStr::from_bytes(b"z\xff")), "x").unwrap();
    fs::write(folder.join("a"), "x").unwrap();
    let cwd = dir.path().to_string_lossy().into_owned();
    let listed = vec![b"build\xff/".to_vec()];
    let walked = super::walk_guard_folders(&cwd, &listed, &HashSet::new()).unwrap();
    assert_eq!(
        walked,
        [
            b"build\xff/".to_vec(),
            b"build\xff/CLAUDE.md".to_vec(),
            b"build\xff/a".to_vec(),
            b"build\xff/z\xff".to_vec(),
        ]
    );
    let missing = vec![b"gone\xff/".to_vec()];
    assert_eq!(
        super::walk_guard_folders(&cwd, &missing, &HashSet::new()).err(),
        Some(ApiError::Request(
            "Could not check gone\u{fffd}/ for agent settings".to_owned()
        ))
    );
}

/// Go's `ls-files -v` tag test: `S`, or a tag that `strings.ToLower` leaves unchanged
/// (a tag with a byte that isn't UTF-8 changes, so it is not one).
#[test]
fn unchecked_tags_follow_go() {
    for (tag, want) in [
        (&b"S"[..], true),
        (b"h", true),
        (b"s", true),
        (b"", true),
        (b"H", false),
        (b"M", false),
        (b"\xff", false),
    ] {
        assert_eq!(super::is_unchecked_tag(tag), want, "{tag:?}");
    }
}
