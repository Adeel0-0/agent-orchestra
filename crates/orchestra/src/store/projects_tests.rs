//! Each test names the Go test in `internal/app` it matches.

use std::path::{Path, PathBuf};

use super::*;
use crate::store::StoreError;
use crate::store::folder::strip_extended_prefix;

/// A temporary folder with `project/` and a data folder, removed when the test ends.
pub(crate) struct Layout {
    pub(crate) root: PathBuf,
    pub(crate) project: PathBuf,
    pub(crate) data: PathBuf,
    pub(crate) store: Option<Store>,
}

impl Layout {
    /// Go's `tempLayout` plus `openTestStore(root/data)`.
    pub(crate) fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("orchestra-projects-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("project")).unwrap();
        let data = root.join("data");
        let store = Some(Store::open(&data).unwrap());
        Self {
            project: root.join("project"),
            root,
            data,
            store,
        }
    }

    pub(crate) fn store(&mut self) -> &mut Store {
        self.store.as_mut().unwrap()
    }

    pub(crate) fn reopen(&mut self) {
        self.store.take().unwrap().close().unwrap();
        self.store = Some(crate::store::tests::open_store(&self.data));
    }

    /// `AddProject(project)`.
    pub(crate) fn add_project(&mut self) -> Project {
        let path = text(&self.project.to_string_lossy());
        self.store().add_project(&path).unwrap()
    }

    /// `CreateSession(pid, player, nil, "edit", title, nil)`.
    pub(crate) fn session(&mut self, pid: &str, player: &str, title: &Value) -> Session {
        let (player, mode) = (text(player), text("edit"));
        let new = NewSession {
            player: &player,
            model: &Value::Null,
            effort: &Value::Null,
            permission: &mode,
            title,
        };
        self.store().create_session(pid, &new, None).unwrap()
    }
}

impl Drop for Layout {
    fn drop(&mut self) {
        if let Some(store) = self.store.take() {
            let _ = store.close();
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub(crate) fn text(s: &str) -> Value {
    Value::String(s.to_owned())
}

fn path_value(p: &Path) -> Value {
    text(&p.to_string_lossy())
}

fn request_error(result: Result<impl std::fmt::Debug, StoreError>) -> &'static str {
    match result {
        Err(StoreError::Request(msg)) => msg,
        other => panic!("want a request error, got {other:?}"),
    }
}

/// Go: `TestStoreProjectDedupAndSessionSurviveReopen`.
#[test]
fn project_dedup_and_session_survive_reopen() {
    let mut f = Layout::new("dedup");
    let p = f.add_project();
    let s = f.session(&p.id, "codex", &Value::Null);
    assert_eq!(f.store().projects().unwrap().len(), 1);
    let dotted = format!("{}{}.", f.project.display(), std::path::MAIN_SEPARATOR);
    f.store().add_project(&text(&dotted)).unwrap();
    let project = f.project.to_string_lossy().into_owned();
    if project.contains('\\') {
        // Windows: different case and slashes are the same folder.
        let other = format!(
            "{}{}",
            project[..1].to_uppercase(),
            project[1..].replace('\\', "/")
        );
        f.store().add_project(&text(&other)).unwrap();
    }
    assert_eq!(f.store().projects().unwrap().len(), 1);
    f.reopen();
    let got = f.store().session(&s.id).unwrap();
    assert_eq!(got.project_id, s.project_id);
    assert_eq!(got.title, "New session");
    assert_eq!(got.status, "idle");
    assert_eq!(got.created, got.updated);
}

/// Go: `TestStoreInvalidPathsIDsAndAgentsAreRejected`.
#[test]
fn invalid_paths_ids_and_agents_are_rejected() {
    let mut f = Layout::new("invalid");
    let file = f.root.join("a-file");
    fs::write(&file, "x").unwrap();
    let bad_paths = [
        path_value(&f.root.join("missing")),
        path_value(&file),
        text(""),
        text("   "),
        Value::Null,
        Value::Number(5.0),
    ];
    for path in &bad_paths {
        request_error(f.store().add_project(path));
    }
    assert!(matches!(
        f.store().session("../escape"),
        Err(StoreError::NotFound("Unknown session"))
    ));
    let p = f.add_project();
    let long = "x".repeat(201);
    let cases: [(Value, Value, Value, Value, &str); 5] = [
        (
            text("unknown"),
            Value::Null,
            text("edit"),
            Value::Null,
            "Unknown player",
        ),
        (
            text("codex"),
            Value::Null,
            text("root"),
            Value::Null,
            "Unknown permission mode",
        ),
        (
            text("codex"),
            text(" "),
            text("edit"),
            Value::Null,
            "model must be a non-empty string or null",
        ),
        (
            text("openrouter"),
            Value::Null,
            text("edit"),
            Value::Null,
            "OpenRouter requires a model",
        ),
        (
            text("codex"),
            Value::Null,
            text("edit"),
            text(&long),
            "title must contain 1 to 200 characters",
        ),
    ];
    for (player, model, permission, title, want) in &cases {
        let new = NewSession {
            player,
            model,
            effort: &Value::Null,
            permission,
            title,
        };
        assert_eq!(
            request_error(f.store().create_session(&p.id, &new, None)),
            *want
        );
    }
}

/// Go's messages for each kind of path, checked in Go's order.
#[test]
fn add_project_messages_match_go() {
    let mut f = Layout::new("messages");
    let file = f.root.join("a-file");
    fs::write(&file, "x").unwrap();
    let cases = [
        (Value::Bool(true), "path must be a non-empty folder path"),
        (
            text(" \u{1c}\u{3000}\t"),
            "path must be a non-empty folder path",
        ),
        (
            path_value(&f.root.join("missing")),
            "Project folder does not exist",
        ),
        (text("a\u{0}b"), "Project folder does not exist"),
        (path_value(&file), "Project path must be a folder"),
    ];
    for (path, want) in &cases {
        assert_eq!(
            request_error(f.store().add_project(path)),
            *want,
            "{path:?}"
        );
    }
}

/// A relative path is taken from the current folder, and a project's name is its last
/// part (Go's `filepath.Base`).
#[test]
fn a_project_is_named_after_its_folder() {
    let mut f = Layout::new("name");
    let p = f.add_project();
    assert_eq!(p.name, "project");
    assert_eq!(
        p.path,
        normcase(&resolve_strict(&f.project.to_string_lossy()).unwrap())
    );
    assert_eq!(p.id.len(), 32);
    // Adding it again keeps the id and refreshes last_opened.
    std::thread::sleep(std::time::Duration::from_millis(20));
    let again = f.add_project();
    assert_eq!(again.id, p.id);
    assert!(again.last_opened > p.last_opened);
}

#[test]
fn project_names_follow_go() {
    if cfg!(windows) {
        assert_eq!(project_name(r"C:\"), r"C:\");
        assert_eq!(project_name(r"\\srv\share"), r"\\srv\share");
        assert_eq!(project_name(r"\\srv\share\dir"), "dir");
        assert_eq!(project_name(r"D:\a\b"), "b");
    } else {
        assert_eq!(project_name("/"), "/");
        assert_eq!(project_name("/a/b"), "b");
    }
}

#[test]
fn extended_prefixes_are_stripped_like_go() {
    assert_eq!(strip_extended_prefix(r"\\?\D:\x"), r"D:\x");
    assert_eq!(strip_extended_prefix(r"\\?\UNC\srv\share"), r"\\srv\share");
    assert_eq!(
        strip_extended_prefix(r"\\?\Volume{1}\x"),
        r"\\?\Volume{1}\x"
    );
    assert_eq!(strip_extended_prefix(r"D:\x"), r"D:\x");
}

#[test]
fn normcase_is_go_s() {
    if cfg!(windows) {
        assert_eq!(normcase("C:/Ab/\u{130}"), "c:\\ab\\i");
    } else {
        assert_eq!(normcase("/Ab/C"), "/Ab/C");
    }
}

/// A link to the folder registers the folder it points to.
#[test]
fn links_are_resolved() {
    let mut f = Layout::new("links");
    let link = f.root.join("link");
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&f.project, &link).is_ok();
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(&f.project, &link).is_ok();
    if !made {
        eprintln!("skipped: no symlink privilege");
        return;
    }
    let p = f.add_project();
    let through = f.store().add_project(&path_value(&link)).unwrap();
    assert_eq!(through.id, p.id);
    assert_eq!(f.store().projects().unwrap().len(), 1);
}

/// Review L4: a folder whose resolved path isn't valid Unicode is refused, not stored
/// with its bad parts replaced (which could name a different folder). Go keeps the
/// bytes; see `docs/rust/PORTING.md`.
#[test]
fn a_folder_that_is_not_unicode_is_refused() {
    let mut f = Layout::new("not-unicode");
    let link = f.root.join("link");
    #[cfg(unix)]
    let made = {
        use std::os::unix::ffi::OsStrExt as _;
        let bad = f.root.join(std::ffi::OsStr::from_bytes(b"bad\xff"));
        std::fs::create_dir(&bad).unwrap();
        std::os::unix::fs::symlink(&bad, &link).is_ok()
    };
    #[cfg(windows)]
    let made = {
        use std::os::windows::ffi::OsStringExt as _;
        let mut wide: Vec<u16> = f
            .root
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .collect();
        wide.extend("\\bad".encode_utf16());
        wide.push(0xD800);
        let bad = PathBuf::from(std::ffi::OsString::from_wide(&wide));
        std::fs::create_dir(&bad).unwrap();
        // A junction needs no privilege.
        std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(&bad)
            .output()
            .is_ok_and(|out| out.status.success())
    };
    assert!(made, "the link was not made");
    // The folder the replaced path would name.
    std::fs::create_dir(f.root.join("bad\u{FFFD}")).unwrap();
    assert_eq!(
        request_error(f.store().add_project(&path_value(&link))),
        "Project folder does not exist"
    );
    assert!(f.store().projects().unwrap().is_empty());
}

#[test]
fn session_values_are_checked_like_go() {
    let mut f = Layout::new("values");
    let p = f.add_project();
    let model = "m".repeat(256);
    let (codex, edit, router) = (text("codex"), text("edit"), text("openrouter"));
    static NO_EFFORT: Value = Value::Null;
    fn with<'a>(
        router: &'a Value,
        edit: &'a Value,
        model: &'a Value,
        title: &'a Value,
    ) -> NewSession<'a> {
        NewSession {
            player: router,
            model,
            effort: &NO_EFFORT,
            permission: edit,
            title,
        }
    }

    let s = f
        .store()
        .create_session(
            &p.id,
            &with(&router, &edit, &text(&model), &text(&"t".repeat(200))),
            Some("abc"),
        )
        .unwrap();
    assert_eq!(s.model.as_deref(), Some(model.as_str()));
    assert_eq!(s.base_commit.as_deref(), Some("abc"));
    let too_long = format!("{model}m");
    assert_eq!(
        request_error(f.store().create_session(
            &p.id,
            &with(&router, &edit, &text(&too_long), &Value::Null),
            None
        )),
        "model must be a non-empty string or null"
    );
    assert_eq!(
        request_error(f.store().create_session(
            &p.id,
            &with(&router, &edit, &Value::Bool(true), &Value::Null),
            None
        )),
        "model must be a non-empty string or null"
    );
    let bad_title = NewSession {
        player: &codex,
        model: &Value::Null,
        effort: &Value::Null,
        permission: &edit,
        title: &Value::Number(1.0),
    };
    assert_eq!(
        request_error(f.store().create_session(&p.id, &bad_title, None)),
        "title must contain 1 to 200 characters"
    );
    assert!(matches!(
        f.store().create_session("missing", &bad_title, None),
        Err(StoreError::NotFound("Unknown project"))
    ));
    assert!(matches!(
        f.store().sessions("missing"),
        Err(StoreError::NotFound("Unknown project"))
    ));
}

/// Sessions come newest first, by their last change.
#[test]
fn sessions_are_listed_most_recently_updated_first() {
    let mut f = Layout::new("order");
    let p = f.add_project();
    let a = f.session(&p.id, "codex", &text("a"));
    std::thread::sleep(std::time::Duration::from_millis(20));
    let b = f.session(&p.id, "claude", &text("b"));
    let ids: Vec<String> = f
        .store()
        .sessions(&p.id)
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(ids, [b.id.clone(), a.id.clone()]);
    std::thread::sleep(std::time::Duration::from_millis(20));
    f.store().update_session_status(&a.id, "idle").unwrap();
    let ids: Vec<String> = f
        .store()
        .sessions(&p.id)
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(ids, [a.id, b.id]);
}
