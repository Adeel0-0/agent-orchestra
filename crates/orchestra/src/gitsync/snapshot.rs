//! What a handoff hands off, as a fingerprint of the work tree (Go: the S01 part of
//! `internal/gitsync/gitsync.go`): HEAD and the tree `git add .` would commit, without
//! the runtime folder's new files.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write as _};

use orchestra_platform::gopath::{self, Style};

use super::Engine;
use crate::core::bus::retry_sharing;
use crate::core::config::{PathError, is_not_exist};

/// The tree without files, which git knows by this name in every repository.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// How many names Go's `os.MkdirTemp` tries.
const TEMP_DIR_TRIES: usize = 10_000;

/// Extra environment variables of one git command.
type Env = BTreeMap<String, String>;

/// What a handoff hands off (Go: `Snapshot`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// The commit at HEAD, "" before the first commit.
    pub head: String,
    /// The tree that [`Engine::stage_all`] would stage and [`Engine::commit`] record.
    pub tree: String,
}

impl Engine {
    /// `git add .`, leaving out [`Engine::exclude`] (Go: `StageAll`).
    pub fn stage_all(&mut self) -> bool {
        let has_head =
            !self.exclude.is_empty() && self.run(&["rev-parse", "--verify", "-q", "HEAD"]).success;
        self.stage(&Env::new(), has_head)
    }

    /// Runs `git add .`, then unstages the files under [`Engine::exclude`] that HEAD
    /// doesn't have: the ones the daemon writes (Go: `stage`). Tracked files there are
    /// staged like any other. (An exclude pathspec would do it in one step, but
    /// `git add` fails when that pathspec names a folder `.gitignore` already ignores.)
    /// `has_head` says whether HEAD exists. The paths are relative to the root
    /// (`--relative`), as the reset reads them: the root may be a subfolder.
    fn stage(&mut self, env: &Env, has_head: bool) -> bool {
        if !self.git_env(env, &["add", "."]) {
            return false;
        }
        if self.exclude.is_empty() {
            return true;
        }
        // Plain paths, whatever GIT_*_PATHSPECS the daemon inherited.
        let mut literal = Env::from(
            [
                ("GIT_LITERAL_PATHSPECS", "1"),
                ("GIT_GLOB_PATHSPECS", ""),
                ("GIT_NOGLOB_PATHSPECS", ""),
                ("GIT_ICASE_PATHSPECS", ""),
            ]
            .map(|(name, value)| (name.to_owned(), value.to_owned())),
        );
        literal.extend(env.clone());
        let list: &[&str] = if has_head {
            &[
                "diff",
                "--cached",
                "--name-only",
                "--relative",
                "-z",
                "--no-renames",
                "--diff-filter=A",
                "HEAD",
                "--",
                &self.exclude,
            ]
        } else {
            // Before the first commit, every entry is new.
            &["ls-files", "-z", "--", &self.exclude]
        };
        let res = self.run_env(&literal, list);
        if !res.success {
            let msg = format!("listing new runtime files failed: {}", res.stderr.trim());
            return self.fail(msg);
        }
        if res.stdout.is_empty() {
            return true;
        }
        let tmp = match Scratch::new("orchestra-paths-") {
            Ok(tmp) => tmp,
            Err(err) => return self.fail(err.to_string()),
        };
        let paths = tmp.file("paths");
        if let Err(err) = write_private(&paths, res.stdout.as_bytes()) {
            return self.fail(err.to_string());
        }
        let from = format!("--pathspec-from-file={paths}");
        self.git_env(&literal, &["reset", "-q", &from, "--pathspec-file-nul"])
    }

    /// Records `msg` as [`Engine::last_error`] and returns `false` (Go: `fail`).
    pub(super) fn fail(&mut self, msg: String) -> bool {
        self.last_error = msg;
        false
    }

    /// Reads HEAD and the tree `git add .` would stage (Go: `Snapshot`). It stages into a
    /// copy of the index, so the real one, and what an agent staged in it, stays as it is.
    /// `None` when any step fails; [`Engine::last_error`] then says why.
    pub fn snapshot(&mut self) -> Option<Snapshot> {
        match self.read_snapshot() {
            Ok(snap) => Some(snap),
            Err(Some(msg)) => {
                self.last_error = msg;
                None
            }
            Err(None) => None,
        }
    }

    /// [`Engine::snapshot`]; the error is the text to record, or `None` when the failed
    /// step has already recorded its own.
    fn read_snapshot(&mut self) -> Result<Snapshot, Option<String>> {
        let head = self.head();
        let res = self.run(&["rev-parse", "--git-path", "index"]);
        if !res.success {
            return Err(Some(format!(
                "could not find the index: {}",
                res.stderr.trim()
            )));
        }
        let mut index = res.stdout.trim().to_owned();
        if !gopath::is_abs(Style::NATIVE, &index) {
            index = gopath::join(Style::NATIVE, &self.root, &index);
        }
        let text = |err: PathError| Some(err.to_string());
        let tmp = Scratch::new("orchestra-index-").map_err(text)?;
        let copy = tmp.file("index");
        copy_with_time(&index, &copy).map_err(text)?;
        let env = Env::from([("GIT_INDEX_FILE".to_owned(), copy)]);
        if !self.stage(&env, !head.is_empty()) {
            return Err(None);
        }
        let res = self.run_env(&env, &["write-tree"]);
        if !res.success {
            return Err(Some(format!("write-tree failed: {}", res.stderr.trim())));
        }
        let tree = res.stdout.trim().to_owned();
        if tree.is_empty() {
            return Err(Some("write-tree printed no tree".to_owned()));
        }
        Ok(Snapshot { head, tree })
    }

    /// The tree of the real index (`git write-tree`), "" if git fails (Go: `StagedTree`).
    #[must_use]
    pub fn staged_tree(&self) -> String {
        self.output(&["write-tree"])
    }

    /// A command's trimmed output, "" if it fails (Go: `output`).
    pub(super) fn output(&self, args: &[&str]) -> String {
        let res = self.run(args);
        if res.success {
            res.stdout.trim().to_owned()
        } else {
            String::new()
        }
    }

    /// The paths that differ between two trees ("" is the empty tree), none if git fails
    /// (Go: `ChangedBetween`).
    #[must_use]
    pub fn changed_between(&self, a: &str, b: &str) -> Vec<String> {
        let res = self.run(&[
            "diff-tree",
            "-r",
            "--name-only",
            "--no-renames",
            "-z",
            or_empty(a),
            or_empty(b),
            "--",
        ]);
        if !res.success {
            return Vec::new();
        }
        res.stdout
            .split('\0')
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// Removes `commit`, just made on top of `head` ("" before the first commit), keeping
    /// the index and files (Go: `UndoCommit`). It refuses unless `commit` is still the
    /// branch tip and `head` its only parent, and moves the branch only from it, so nobody
    /// else's commit is dropped.
    pub fn undo_commit(&mut self, commit: &str, head: &str) -> bool {
        if self.head() != commit || !self.is_on_top_of(commit, head) {
            return self.fail("HEAD moved since the commit; not undoing it".to_owned());
        }
        if head.is_empty() {
            return self.git(&["update-ref", "-d", "HEAD", commit]);
        }
        self.git(&["update-ref", "HEAD", head, commit])
    }
}

/// `tree`, or the empty tree's name for "".
fn or_empty(tree: &str) -> &str {
    if tree.is_empty() { EMPTY_TREE } else { tree }
}

/// A new private folder in the system's temporary folder, removed when dropped (Go:
/// `os.MkdirTemp` and `defer os.RemoveAll`).
pub(super) struct Scratch(String);

impl Scratch {
    pub(super) fn new(prefix: &str) -> Result<Self, PathError> {
        let mut parent = std::env::temp_dir().to_string_lossy().into_owned();
        if cfg!(unix) && parent.is_empty() {
            // An empty TMPDIR, which Go reads as no TMPDIR.
            "/tmp".clone_into(&mut parent);
        }
        Self::new_in(&parent, prefix)
    }

    /// A new folder in `parent` (Go: `os.MkdirTemp`).
    pub(super) fn new_in(parent: &str, prefix: &str) -> Result<Self, PathError> {
        let mut tries = 0;
        loop {
            let mut random = [0_u8; 4];
            getrandom::fill(&mut random).map_err(|err| {
                PathError::new("mkdir", parent, io::Error::other(err.to_string()))
            })?;
            let name = format!("{prefix}{}", u32::from_le_bytes(random));
            let path = gopath::join(Style::NATIVE, parent, &name);
            tries += 1;
            match make_private_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(err)
                    if err.kind() == io::ErrorKind::AlreadyExists && tries < TEMP_DIR_TRIES => {}
                Err(err) => return Err(PathError::new("mkdir", &path, err)),
            }
        }
    }

    pub(super) fn path(&self) -> &str {
        &self.0
    }

    pub(super) fn file(&self, name: &str) -> String {
        gopath::join(Style::NATIVE, &self.0, name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Makes the folder `path`, for this user only on Unix (Go: mode 0700).
fn make_private_dir(path: &str) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(false); // an existing folder is an error, as in Go
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// Writes a new file for this user only (Go: `os.WriteFile` with mode 0600, in a folder
/// that was just made).
fn write_private(path: &str, data: &[u8]) -> Result<fs::File, PathError> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options
        .open(path)
        .map_err(|err| PathError::new("open", path, err))?;
    file.write_all(data)
        .map_err(|err| PathError::new("write", path, err))?;
    Ok(file)
}

/// Copies a file for this user only and keeps its modification time (Go: `copyWithTime`):
/// git compares the index's with the files' to notice an edit made right after staging. The
/// time is read first, so an index replaced meanwhile looks older, which only makes git look
/// closer. A file that doesn't exist is not copied. Windows briefly refuses the index while
/// another git replaces it, such as the daemon's `git status`, so reading it is tried again
/// (Go gives up; see `docs/rust/PORTING.md`).
fn copy_with_time(from: &str, to: &str) -> Result<(), PathError> {
    let time = match fs::metadata(from).and_then(|info| info.modified()) {
        Err(err) if is_not_exist(&err) => return Ok(()),
        time => time.map_err(|err| PathError::new("stat", from, err))?,
    };
    let mut data = Vec::new();
    let read = retry_sharing(|| {
        data = fs::read(from)?;
        Ok(())
    });
    match read {
        Err(err) if is_not_exist(&err) => return Ok(()),
        read => read.map_err(|err| PathError::new("open", from, err))?,
    }
    write_private(to, &data)?
        .set_modified(time)
        .map_err(|err| PathError::new("chtimes", to, err))
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod tests;
