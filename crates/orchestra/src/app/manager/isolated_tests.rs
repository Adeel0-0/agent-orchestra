//! Isolated sessions, ported from Go's `internal/app/review_test.go`. Each test names
//! the Go test it matches.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::app::errors::ApiError;
use crate::app::gitread::tests::have_git;
use crate::app::hub::{Hub, SharedStore};
use crate::app::manager::tests::{ControlledPlayer, Shared};
use crate::app::manager::{Factory, Manager, lock, with_store, within};
use crate::app::test_dir::TestDir;
use crate::app::worktree::tests::{git, git_project, write_file};
use crate::gojson::Value;
use crate::players::Player;
use crate::store::{NewSession, Session, Store};

/// Go's `reviewFixture`: a real git project with a store and a manager whose factory
/// hands every session its own controlled player.
struct Review {
    project: PathBuf,
    data: PathBuf,
    store: SharedStore,
    manager: Arc<Manager>,
    pid: String,
    players: Arc<Mutex<HashMap<String, Arc<ControlledPlayer>>>>,
    _dir: TestDir,
}

impl Review {
    fn new(name: &str) -> Option<Self> {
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
        let players: Arc<Mutex<HashMap<String, Arc<ControlledPlayer>>>> = Arc::default();
        let handed = Arc::clone(&players);
        let factory: Factory = Arc::new(move |s: &Session, _cwd: &str| {
            let p = Arc::clone(
                lock(&handed)
                    .entry(s.id.clone())
                    .or_insert_with(ControlledPlayer::new),
            );
            let p: Box<dyn Player> = Box::new(Shared(p));
            Ok(p)
        });
        let manager = Arc::new(Manager::new(
            Arc::clone(&store),
            Arc::new(Hub::new()),
            Some(factory),
            None,
        ));
        Some(Self {
            project,
            data,
            store,
            manager,
            pid,
            players,
            _dir: dir,
        })
    }

    /// Go's `f.isolated`.
    fn isolated(&self) -> Session {
        let head = git(&self.project, &["rev-parse", "HEAD"]);
        self.create(&Value::String("codex".to_owned()), &head)
            .unwrap()
    }

    fn create(&self, player: &Value, base: &str) -> Result<Session, ApiError> {
        let mode = Value::String("edit".to_owned());
        let new = NewSession {
            player,
            model: &Value::Null,
            permission: &mode,
            title: &Value::Null,
        };
        self.manager.create_isolated_session(&self.pid, &new, base)
    }

    fn player(&self, sid: &str) -> Arc<ControlledPlayer> {
        Arc::clone(lock(&self.players).get(sid).unwrap())
    }

    fn start(&self, sid: &str, prompt: &str) -> Result<(), ApiError> {
        self.manager
            .start(sid, &Value::String(prompt.to_owned()), &[])
    }

    fn status(&self, sid: &str) -> String {
        with_store(&self.store, |s| s.session(sid)).unwrap().status
    }

    /// Go's `f.finishTurn`.
    fn finish_turn(&self, sid: &str) {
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
        if let Some(store) = lock(&self.store).take() {
            let _ = store.close();
        }
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn worktree(s: &Session) -> PathBuf {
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
