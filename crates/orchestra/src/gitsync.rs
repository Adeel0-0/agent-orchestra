//! The git steps of the handoff pipeline (Go: `internal/gitsync`, Python's
//! `orchestra/git_sync.py`). Every step goes through one helper that records the last
//! failure's error output.

pub mod address;
mod pin;
mod publish;
mod pushguard;
pub mod route;
mod snapshot;

pub use address::hide_credentials;
pub use pin::Pin;
pub use pushguard::PushGuard;
pub use route::Route;
pub use snapshot::Snapshot;

use std::collections::BTreeMap;

use orchestra_platform::go_quote;
use orchestra_platform::gopath::{self, Style};

use crate::runner::{Command, Options, RunResult, Runner};

/// How much of a failed step's error output is kept, in characters (Go:
/// `maxErrorChars`).
const MAX_ERROR_CHARS: usize = 2000;

/// The working tree's state, as `status` and the daemon report it (Go: `Status`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// The current branch, or "unknown".
    pub branch: String,
    /// The short HEAD commit, or "unknown".
    pub head_sha: String,
    /// Whether nothing has changed.
    pub is_clean: bool,
    /// The changed files.
    pub changed_files: Vec<String>,
}

/// Runs git in [`Engine::root`] (Go: `Engine`).
#[derive(Debug, Clone)]
pub struct Engine {
    /// The repository folder, as an absolute path.
    pub root: String,
    /// The stderr (or stdout) of the most recent failed step, its last 2000 characters.
    pub last_error: String,
    /// A folder (relative to [`Engine::root`], with `/`) whose new files are never staged
    /// or fingerprinted: the runtime folder, which changes after every release. "" for none.
    pub exclude: String,
    runner: Runner,
}

impl Engine {
    /// An engine for the repository at `root` (Go: `New`).
    #[must_use]
    pub fn new(root: &str) -> Self {
        let runner = Runner::new(root);
        Self {
            root: runner.default_cwd.clone(),
            last_error: String::new(),
            exclude: String::new(),
            runner,
        }
    }

    fn run(&self, args: &[&str]) -> RunResult {
        self.run_env(&BTreeMap::new(), args)
    }

    /// Runs git with extra environment variables (Go: `runEnv`).
    fn run_env(&self, env: &BTreeMap<String, String>, args: &[&str]) -> RunResult {
        let argv = std::iter::once("git").chain(args.iter().copied());
        let options = Options {
            env: env.clone(),
            ..Options::default()
        };
        self.runner.run(&Command::args(argv), &options)
    }

    /// Runs one step and records its error output if it fails (Go: `git`).
    fn git(&mut self, args: &[&str]) -> bool {
        self.git_env(&BTreeMap::new(), args)
    }

    /// [`Engine::git`] with extra environment variables (Go: `gitEnv`).
    fn git_env(&mut self, env: &BTreeMap<String, String>, args: &[&str]) -> bool {
        let res = self.run_env(env, args);
        if !res.success {
            let msg = if res.stderr.trim().is_empty() {
                &res.stdout
            } else {
                &res.stderr
            };
            self.last_error = last_chars(msg);
        }
        res.success
    }

    /// Whether [`Engine::root`] is inside a work tree (Go: `IsGitRepo`).
    #[must_use]
    pub fn is_git_repo(&self) -> bool {
        let res = self.run(&["rev-parse", "--is-inside-work-tree"]);
        res.success && res.stdout.trim() == "true"
    }

    /// Reads the branch, the short HEAD and the changed files (Go: `Status`).
    #[must_use]
    pub fn status(&self) -> Status {
        let mut st = Status {
            branch: "unknown".to_owned(),
            head_sha: "unknown".to_owned(),
            is_clean: false,
            changed_files: Vec::new(),
        };
        let res = self.run(&["rev-parse", "--abbrev-ref", "HEAD"]);
        if res.success {
            st.branch = res.stdout.trim().to_owned();
        }
        let res = self.run(&["rev-parse", "--short", "HEAD"]);
        if res.success {
            st.head_sha = res.stdout.trim().to_owned();
        }
        let res = self.run(&["status", "--porcelain=v1", "-z"]);
        st.changed_files = parse_porcelain_z(&res.stdout);
        st.is_clean = st.changed_files.is_empty();
        st
    }

    /// `git commit -m <message>` (Go: `Commit`).
    pub fn commit(&mut self, message: &str) -> bool {
        self.git(&["commit", "-m", message])
    }

    /// Whether every `(kind, name)` can be passed to git as a plain argument (Go:
    /// `plainNames`). If one can't, [`Engine::last_error`] says why ([`name_error`]) and
    /// git is not run.
    fn plain_names(&mut self, names: &[(&str, &str)]) -> bool {
        for (kind, value) in names {
            let msg = name_error(kind, value);
            if !msg.is_empty() {
                self.last_error = msg;
                return false;
            }
        }
        true
    }

    /// `git fetch <remote> --prune` (Go: `Fetch`). A remote git would misread is refused
    /// without running git.
    pub fn fetch(&mut self, remote: &Pin) -> bool {
        if !self.plain_names(&[("remote", &remote.remote)]) {
            return false;
        }
        self.git_env(&remote.env, &["fetch", &remote.remote, "--prune"])
    }

    /// Moves the remote branch `target` up to `source`, a commit or a local branch, with
    /// `git push <remote> <source>:refs/heads/<target>` (Go: `FastForwardBranch`). The
    /// remote refuses anything but a fast-forward, and nothing is checked out under the
    /// agents. Names git would misread are refused without running git. With a route that was
    /// read from the repository, git refuses to push to any other address.
    pub fn fast_forward_branch(
        &mut self,
        target: &str,
        source: &str,
        remote: &str,
        route: &Route,
    ) -> bool {
        if !self.plain_names(&[("remote", remote), ("branch", source), ("branch", target)]) {
            return false;
        }
        let refspec = format!("{source}:refs/heads/{target}");
        if route.checked.push_to.is_empty() {
            return self.git(&["push", remote, &refspec]);
        }
        let git_dir = self.git_path(&["--git-common-dir"]);
        let hooks = self.git_path(&["--git-path", "hooks"]);
        let guard = match PushGuard::new(&git_dir, &hooks, route) {
            Ok(guard) => guard,
            Err(err) => return self.fail(err),
        };
        let (config, push) = (guard.config(), guard.push());
        let mut args: Vec<&str> = config.iter().chain(&push).map(String::as_str).collect();
        args.extend([remote, &refspec]);
        self.git_env(guard.env(), &args)
    }

    /// A folder that `git rev-parse` names, as an absolute path; "" if git fails (Go:
    /// `gitPath`).
    fn git_path(&self, args: &[&str]) -> String {
        let args: Vec<&str> = std::iter::once("rev-parse")
            .chain(args.iter().copied())
            .collect();
        let path = self.output(&args);
        if path.is_empty() || gopath::is_abs(Style::NATIVE, &path) {
            return path;
        }
        gopath::join(Style::NATIVE, &self.root, &path)
    }
}

/// First characters that make git read a remote or branch as something else (Go:
/// `misreadPrefixes`): "-" an option (`--upload-pack=`, `--receive-pack=`, `--exec=`,
/// `-x` run commands), "+" a force-push refspec, ":" a delete refspec.
const MISREAD_PREFIXES: [(&str, &str); 3] = [
    ("-", "an option"),
    ("+", "a force-push refspec"),
    (":", "a delete refspec"),
];

/// Why `value` (a remote, branch or upstream, named by `kind`) can't be passed to git
/// as a plain argument, or "" when it can (Go: `NameError`). An empty name is refused
/// too: as a push source it would make `<empty>:refs/heads/x`, a delete.
#[must_use]
pub fn name_error(kind: &str, value: &str) -> String {
    if value.is_empty() {
        return format!("refusing {kind} name {}: it is empty", go_quote(value));
    }
    for (prefix, meaning) in MISREAD_PREFIXES {
        if value.starts_with(prefix) {
            return format!(
                "refusing {kind} name {}: it starts with {}, so git would read it as {meaning}",
                go_quote(value),
                go_quote(prefix)
            );
        }
    }
    String::new()
}

/// `msg` trimmed, keeping only its last [`MAX_ERROR_CHARS`] characters.
fn last_chars(msg: &str) -> String {
    let msg = msg.trim();
    let count = msg.chars().count();
    msg.chars()
        .skip(count.saturating_sub(MAX_ERROR_CHARS))
        .collect()
}

/// Parses `git status --porcelain=v1 -z` (Go: `ParsePorcelainZ`): entries are
/// `XY path\0`, and a rename or copy is followed by its original path as a separate
/// entry. Unlike the Python version, the entry is never trimmed before slicing, so the
/// first character of the file name is kept when X is a space (`" M file"`).
#[must_use]
pub fn parse_porcelain_z(out: &str) -> Vec<String> {
    let mut files = Vec::new();
    let mut entries = out.split('\0');
    while let Some(entry) = entries.next() {
        let bytes = entry.as_bytes();
        if bytes.len() < 4 {
            continue;
        }
        // Go slices bytes; git's status letters are ASCII, so this is a character
        // boundary for anything git prints.
        files.push(String::from_utf8_lossy(&bytes[3..]).into_owned());
        if matches!(bytes[0], b'R' | b'C') {
            entries.next(); // skip the original path
        }
    }
    files
}

#[cfg(test)]
#[path = "gitsync_tests.rs"]
mod tests;
