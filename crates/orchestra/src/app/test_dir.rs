//! A temporary folder for the app tests, removed when dropped (also when a test fails).

use std::path::{Path, PathBuf};

pub(crate) struct TestDir(PathBuf);

impl TestDir {
    /// A new, empty folder named after the test and this process.
    pub(crate) fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("orchestra-app-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        Self(path)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

/// Adds an idle "codex" session in a new project to `store`, as Go's `CreateSession`
/// would (the store can't create sessions yet: PR 3C), and returns its id.
pub(crate) fn add_session(store: &crate::store::Store, project: &Path) -> String {
    use rusqlite::params;
    let (pid, sid) = (format!("p{:031}", 1), format!("{:032x}", 1));
    let conn = store.connection();
    conn.execute(
        "INSERT INTO projects VALUES (?,?,?,?)",
        params![pid, project.to_string_lossy(), "project", 1.5],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO sessions VALUES (?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            sid,
            pid,
            "codex",
            None::<String>,
            "New session",
            None::<String>,
            None::<String>,
            "idle",
            1.5,
            1.5,
            "edit",
            None::<String>
        ],
    )
    .unwrap();
    sid
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
