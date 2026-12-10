//! Reports file changes under the watched paths, debounced (Go: `internal/watcher`, which
//! copies Python's `orchestra/watcher.py`).
//!
//! Go watches each folder on its own with fsnotify and walks the tree itself, skipping
//! ignored folders. Rust asks `notify` to watch each configured folder recursively and
//! drops what Go would never have seen (approved difference, `docs/rust/PORTING.md`):
//! events under a folder Go skips, events for an ignored path, metadata-only changes
//! (Go's `Chmod`) and folders. Accepted paths wait in a set; once nothing new has arrived
//! for the debounce time, the callback gets them sorted, in one call.

pub(crate) mod fnmatch;
pub(crate) mod gorel;

pub use fnmatch::{PatternError, PatternErrorKind, translate};

use fnmatch::{Pattern, normalize};
use notify::event::ModifyKind;
use notify::{Event, EventKind, EventKindMask, RecursiveMode, Watcher as _};
use orchestra_platform::gopath::{self, Style};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Go's `filepath.Separator`.
const SEPARATOR: char = if cfg!(windows) { '\\' } else { '/' };

/// The settings of a watcher: Go's `Watcher` before `Start`.
#[derive(Clone, Debug)]
pub struct Watcher {
    root: String,
    paths: Vec<String>,
    ignore: Vec<String>,
    patterns: Vec<Pattern>,
    debounce: Duration,
}

impl Watcher {
    /// Go's `New`: `root` made absolute (kept as given if that fails), each watch path
    /// joined to it unless absolute, then cleaned. Go panics when an ignore pattern
    /// doesn't compile (`regexp.MustCompile`); Rust returns Go's message as an error.
    pub fn new(
        root: &str,
        watch_paths: &[String],
        ignore: &[String],
        debounce: Duration,
    ) -> Result<Self, PatternError> {
        let root = crate::core::config::go_abs(root).unwrap_or_else(|_| root.to_owned());
        let paths = watch_paths
            .iter()
            .map(|p| {
                let p = if gopath::is_abs(Style::NATIVE, p) {
                    p.clone()
                } else {
                    gopath::join(Style::NATIVE, &root, p)
                };
                gopath::clean(Style::NATIVE, &p)
            })
            .collect();
        let patterns = ignore
            .iter()
            .map(|pat| Pattern::compile(&translate(&normalize(pat))))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            root,
            paths,
            ignore: ignore.to_vec(),
            patterns,
            debounce,
        })
    }

    /// The absolute root folder (Go's `Root`).
    pub fn root(&self) -> &str {
        &self.root
    }

    /// The absolute, cleaned watch paths (Go's `Paths`).
    pub fn paths(&self) -> &[String] {
        &self.paths
    }

    /// Go's `ShouldIgnore`: the ignore patterns applied to a path relative to the root,
    /// with Python's rules: `fnmatch`, plus `dir/*` also ignoring anything that starts
    /// with `dir` (so `.git/*` ignores `.gitignore`).
    pub fn should_ignore(&self, rel: &str) -> bool {
        let norm = normalize(rel);
        self.ignore.iter().zip(&self.patterns).any(|(pat, re)| {
            if re.is_match(&norm) {
                return true;
            }
            let p = normalize(pat);
            p.strip_suffix("/*")
                .is_some_and(|prefix| norm.starts_with(prefix))
        })
    }

    /// Go's `Start`: begins watching on a background thread. `on_change` gets the
    /// absolute paths that changed, sorted, once activity has been quiet for the
    /// debounce time. A panic in `on_change` doesn't stop the watcher.
    pub fn start<F>(self, on_change: F) -> Result<Running, StartError>
    where
        F: FnMut(Vec<String>) + Send + 'static,
    {
        let (tx, rx) = mpsc::channel();
        let events = tx.clone();
        let config = notify::Config::default()
            // Go's walk doesn't enter linked folders.
            .with_follow_symlinks(false)
            // Access and metadata events are dropped below anyway.
            .with_event_kinds(
                EventKindMask::CREATE
                    | EventKindMask::REMOVE
                    | EventKindMask::MODIFY_DATA
                    | EventKindMask::MODIFY_NAME,
            );
        let mut backend = notify::RecommendedWatcher::new(
            move |event| {
                // The loop may have stopped; then the event isn't needed.
                let _ = events.send(Message::Event(event));
            },
            config,
        )
        .map_err(StartError::Notify)?;
        let roots: Vec<Root> = self
            .paths
            .iter()
            .map(|p| Root {
                kind: self.root_kind(p),
                path: p.clone(),
            })
            .collect();
        let mut canonical = Vec::new();
        for (dir, recursive) in &watch_plan(&roots) {
            let mode = if *recursive {
                RecursiveMode::Recursive
            } else {
                RecursiveMode::NonRecursive
            };
            // Go ignores errors from fsnotify's Add.
            if backend.watch(Path::new(dir), mode).is_ok() {
                canonical.extend(canonical_prefix(dir));
            }
        }
        let inner = Arc::new(Inner {
            settings: self,
            roots,
            canonical,
        });
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("orchestra-watcher".to_owned())
            .spawn(move || run(&inner, &rx, &thread_stop, on_change))
            .map_err(StartError::Thread)?;
        Ok(Running {
            backend: Some(backend),
            stop,
            tx,
            thread: Some(thread),
        })
    }

    /// What Go's `addTree` watches for one configured path, decided at start.
    fn root_kind(&self, path: &str) -> RootKind {
        let Ok(meta) = fs::metadata(path) else {
            return RootKind::Nothing;
        };
        if !meta.is_dir() {
            return RootKind::File;
        }
        // Go's WalkDir doesn't follow a link at its root: nothing is watched.
        if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
            return RootKind::Nothing;
        }
        if self.skipped_by_walk(path) {
            return RootKind::Nothing;
        }
        RootKind::Dir
    }

    /// Go's walk check: a folder below the root whose relative path is ignored is skipped
    /// with everything in it. Folders outside the root are never skipped.
    fn skipped_by_walk(&self, dir: &str) -> bool {
        self.rel(dir)
            .is_some_and(|rel| rel != "." && self.should_ignore(&rel))
    }

    /// Go's `rel`: `filepath.Rel(Root, path)`, refused when it leaves the root.
    fn rel(&self, path: &str) -> Option<String> {
        let rel = gorel::rel(&self.root, path)?;
        let up = format!("..{SEPARATOR}");
        if rel == ".." || rel.starts_with(&up) {
            return None;
        }
        Some(rel)
    }

    /// Go's `watched`: the path is a watch path or below one (by text).
    fn watched(&self, path: &str) -> bool {
        self.paths
            .iter()
            .any(|p| path == p || path.starts_with(&format!("{p}{SEPARATOR}")))
    }
}

/// Why watching couldn't start.
#[derive(Debug)]
pub enum StartError {
    /// The system watcher couldn't be created (Go: `fsnotify.NewWatcher`).
    Notify(notify::Error),
    /// The background thread couldn't be started.
    Thread(std::io::Error),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Notify(err) => write!(f, "{err}"),
            Self::Thread(err) => write!(f, "starting the watcher thread: {err}"),
        }
    }
}

impl std::error::Error for StartError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Notify(err) => Some(err),
            Self::Thread(err) => Some(err),
        }
    }
}

/// A running watcher. [`Running::stop`] (or dropping it) is Go's `Stop`: it ends the
/// loop, waits for it, then closes the system watcher. Changes still waiting for the
/// debounce are dropped, as in Go.
pub struct Running {
    backend: Option<notify::RecommendedWatcher>,
    stop: Arc<AtomicBool>,
    tx: Sender<Message>,
    thread: Option<JoinHandle<()>>,
}

impl Running {
    /// Stops watching and waits for the loop to finish.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        self.stop.store(true, Ordering::SeqCst);
        // The loop may have ended already; then nobody needs the wake-up.
        let _ = self.tx.send(Message::Stop);
        // A panic in the loop itself (not the callback) has nothing left to report.
        let _ = thread.join();
        drop(self.backend.take());
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl fmt::Debug for Running {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Running").finish_non_exhaustive()
    }
}

/// What the loop receives.
enum Message {
    Event(notify::Result<Event>),
    Stop,
}

/// What Go watches for one configured path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RootKind {
    /// A folder and every folder below it that isn't skipped.
    Dir,
    /// A single file: its folder, filtered to the file.
    File,
    /// Missing, an ignored folder, or a link to a folder.
    Nothing,
}

#[derive(Clone, Debug)]
struct Root {
    path: String,
    kind: RootKind,
}

/// What the loop needs.
struct Inner {
    settings: Watcher,
    roots: Vec<Root>,
    /// `(canonical, as watched)` folder pairs, for systems that report real paths.
    canonical: Vec<(String, String)>,
}

impl Inner {
    /// The paths of one event that Go would put in its pending set.
    fn changed_paths(&self, event: &Event) -> Vec<String> {
        if is_chmod(&event.kind) {
            return Vec::new();
        }
        event
            .paths
            .iter()
            .filter_map(|path| self.accept(path))
            .collect()
    }

    /// Go's loop checks for one path: watched, in the root, not ignored, not a folder.
    fn accept(&self, path: &Path) -> Option<String> {
        let name = self.as_watched(&path.to_string_lossy());
        let w = &self.settings;
        if !w.watched(&name) || !self.go_watches(&gopath::dir(Style::NATIVE, &name)) {
            return None;
        }
        let rel = w.rel(&name)?;
        if w.should_ignore(&rel) {
            return None;
        }
        if fs::metadata(&name).is_ok_and(|m| m.is_dir()) {
            return None; // Python reports files only
        }
        Some(name)
    }

    /// Writes a canonical path (`/private/var/…` on macOS) with the folder as watched.
    fn as_watched(&self, path: &str) -> String {
        for (canonical, watched) in &self.canonical {
            if path == canonical {
                return watched.clone();
            }
            if let Some(rest) = path.strip_prefix(&format!("{canonical}{SEPARATOR}")) {
                return format!("{watched}{SEPARATOR}{rest}");
            }
        }
        path.to_owned()
    }

    /// Whether Go would have an fsnotify watch on `dir`.
    fn go_watches(&self, dir: &str) -> bool {
        self.roots.iter().any(|root| match root.kind {
            RootKind::Dir => self.walk_reaches(&root.path, dir),
            RootKind::File => dir == gopath::dir(Style::NATIVE, &root.path),
            RootKind::Nothing => false,
        })
    }

    /// Whether Go's walk from `top` reaches `dir`: no folder on the way is skipped.
    fn walk_reaches(&self, top: &str, dir: &str) -> bool {
        let below = if dir == top {
            ""
        } else {
            match dir.strip_prefix(&format!("{top}{SEPARATOR}")) {
                Some(below) => below,
                None => return false,
            }
        };
        let w = &self.settings;
        let mut current = top.to_owned();
        for part in below.split(SEPARATOR).filter(|p| !p.is_empty()) {
            current.push(SEPARATOR);
            current.push_str(part);
            if w.skipped_by_walk(&current) {
                return false;
            }
        }
        true
    }
}

/// The folders to hand to `notify`, and whether each is recursive. A single watched file
/// is watched through its folder, unless a recursive root already covers that folder:
/// `notify` would then replace the recursive watch with a non-recursive one.
fn watch_plan(roots: &[Root]) -> BTreeMap<String, bool> {
    let recursive: Vec<&str> = roots
        .iter()
        .filter(|r| r.kind == RootKind::Dir)
        .map(|r| r.path.as_str())
        .collect();
    let covered = |dir: &str| {
        recursive
            .iter()
            .any(|top| dir == *top || dir.starts_with(&format!("{top}{SEPARATOR}")))
    };
    let mut plan: BTreeMap<String, bool> =
        recursive.iter().map(|d| ((*d).to_owned(), true)).collect();
    for root in roots.iter().filter(|r| r.kind == RootKind::File) {
        let dir = gopath::dir(Style::NATIVE, &root.path);
        if !covered(&dir) {
            plan.entry(dir).or_insert(false);
        }
    }
    plan
}

/// Go drops events that are only `Chmod`. In `notify` that is a metadata change, and
/// access events (open, close) which fsnotify doesn't report.
fn is_chmod(kind: &EventKind) -> bool {
    matches!(
        kind,
        EventKind::Access(_) | EventKind::Modify(ModifyKind::Metadata(_))
    )
}

/// The real path of a watched folder when it differs from the text, on systems whose
/// watcher may report real paths (macOS FSEvents reports `/private/var/…` for `/var/…`).
fn canonical_prefix(dir: &str) -> Option<(String, String)> {
    if cfg!(windows) {
        return None;
    }
    let real = fs::canonicalize(dir).ok()?;
    let real = real.to_string_lossy().into_owned();
    (real != dir).then(|| (real, dir.to_owned()))
}

/// Go's `loop`.
fn run<F>(inner: &Inner, rx: &Receiver<Message>, stop: &AtomicBool, mut on_change: F)
where
    F: FnMut(Vec<String>),
{
    let mut pending: BTreeSet<String> = BTreeSet::new();
    let mut deadline: Option<Instant> = None;
    loop {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        if let Some(due) = deadline
            && Instant::now() >= due
        {
            deadline = None;
            deliver(&mut pending, &mut on_change);
            continue;
        }
        let message = match deadline {
            None => match rx.recv() {
                Ok(message) => message,
                Err(_) => return,
            },
            Some(due) => match rx.recv_timeout(due.saturating_duration_since(Instant::now())) {
                Ok(message) => message,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            },
        };
        match message {
            Message::Stop => return,
            // Like Python's polling loop, a watch error is not fatal.
            Message::Event(Err(_)) => {}
            Message::Event(Ok(event)) => {
                let changed = inner.changed_paths(&event);
                if !changed.is_empty() {
                    pending.extend(changed);
                    // The timer restarts on every accepted change. A debounce too long
                    // for the clock never fires, like a Go timer set centuries ahead.
                    deadline = Instant::now().checked_add(inner.settings.debounce);
                }
            }
        }
    }
}

/// Hands the pending paths, sorted by their bytes as Go's `sort.Strings` does, to the
/// callback in one call. A panic in the callback must not stop the watcher.
fn deliver<F>(pending: &mut BTreeSet<String>, on_change: &mut F)
where
    F: FnMut(Vec<String>),
{
    if pending.is_empty() {
        return;
    }
    let paths: Vec<String> = std::mem::take(pending).into_iter().collect();
    let _ = catch_unwind(AssertUnwindSafe(|| on_change(paths)));
}

#[cfg(test)]
#[path = "watcher_tests.rs"]
mod tests;
