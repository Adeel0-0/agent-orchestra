//! Which work a handoff may publish (Go: the S01 part of `internal/daemon/daemon.go`):
//! only the tree the agent released, at the HEAD it released it on.

use orchestra_platform::gopath::{self, Style};

use crate::core::config::Config;
use crate::core::model::Map;
use crate::gitsync::{Engine, Snapshot};
use crate::gojson::Value;
use crate::watcher::gorel;

/// Go's `filepath.Separator`.
const SEPARATOR: char = if cfg!(windows) { '\\' } else { '/' };

/// How many changed paths a failure names.
const SHOWN_PATHS: usize = 20;

/// The git engine for `cfg`'s workspace (Go: `NewGit`). The runtime folder is left out of
/// staging and of handoff snapshots when it lies inside the workspace: the daemon writes
/// its events and lock there after every release.
#[must_use]
pub fn new_git(cfg: &Config) -> Engine {
    let mut git = Engine::new(&cfg.workspace_root);
    let runtime = gopath::join(Style::NATIVE, &git.root, &cfg.orchestra_dir);
    if let Some(rel) = gorel::rel(&git.root, &runtime)
        && rel != "."
        && rel != ".."
        && !rel.starts_with(&format!("..{SEPARATOR}"))
    {
        git.exclude = rel.replace(SEPARATOR, "/");
    }
    git
}

/// Reads the `snapshot` a release recorded, `{"head": ..., "tree": ...}`; `None` without a
/// usable one (Go: `snapshotOf`).
pub(super) fn snapshot_of(payload: &Map) -> Option<Snapshot> {
    let Some(Value::Object(recorded)) = payload.get("snapshot") else {
        return None;
    };
    match (recorded.get("head"), recorded.get("tree")) {
        (Some(Value::String(head)), Some(Value::String(tree))) if !tree.is_empty() => {
            Some(Snapshot {
                head: head.clone(),
                tree: tree.clone(),
            })
        }
        _ => None,
    }
}

/// The payload member that [`snapshot_of`] reads.
pub(super) fn snapshot_member(snap: Snapshot) -> (String, Value) {
    let members = Map::from([
        ("head".to_owned(), Value::String(snap.head)),
        ("tree".to_owned(), Value::String(snap.tree)),
    ]);
    ("snapshot".to_owned(), Value::Object(members))
}

/// Says what differs between the tree found and the one handed off: whether HEAD moved,
/// and the first paths that changed (Go: `treeChanged`).
pub(super) fn tree_changed(git: &Engine, what: &str, got: &Snapshot, want: &Snapshot) -> String {
    let mut parts = Vec::new();
    if got.head != want.head {
        parts.push("HEAD moved".to_owned());
    }
    if got.tree != want.tree {
        let mut names = git.changed_between(&want.tree, &got.tree);
        if names.len() > SHOWN_PATHS {
            let more = names.len() - SHOWN_PATHS;
            names.truncate(SHOWN_PATHS);
            names.push(format!("and {more} more"));
        }
        if !names.is_empty() {
            parts.push(names.join(", "));
        }
    }
    if parts.is_empty() {
        return what.to_owned();
    }
    format!("{what}: {}", parts.join("; "))
}
