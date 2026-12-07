//! Each test names the Go test in `internal/watcher` (`watcher_test.go`) it matches.
//! Extra tests check what Go 1.27.2 reported on Windows for the same steps (measured with
//! a throwaway Go test calling `watcher.New`/`Start` with a 200 ms debounce).
//!
//! Filesystem tests wait generously (CI machines can be slow) but still fail when the
//! code is wrong: each one ends by proving the watcher is alive with a marker file, so a
//! missing report can't pass as "nothing happened".

use super::*;
use notify::event::{AccessKind, CreateKind, DataChange, MetadataKind, RemoveKind, RenameMode};
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A new empty temporary folder, removed when the test ends.
struct TempDir(String);

impl TempDir {
    fn new() -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("orchestra-watch-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(gopath::clean(Style::NATIVE, path.to_str().unwrap()))
    }

    fn join(&self, rel: &str) -> String {
        gopath::join(
            Style::NATIVE,
            &self.0,
            &rel.replace('/', &SEPARATOR.to_string()),
        )
    }

    fn write(&self, rel: &str, data: &str) {
        fs::write(self.join(rel), data).unwrap();
    }

    fn mkdir(&self, rel: &str) {
        fs::create_dir_all(self.join(rel)).unwrap();
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn owned(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

/// Go's `defaultIgnore` in `watcher_test.go`.
fn default_ignore() -> Vec<String> {
    owned(&[
        ".git/*",
        ".orchestra/*",
        "node_modules/*",
        "__pycache__/*",
        "*.pyc",
        "*.log",
        ".next/*",
        "dist/*",
        "build/*",
    ])
}

/// One callback: when it came, and the paths.
type Call = (Instant, Vec<String>);

/// Every callback, in order.
#[derive(Clone, Default)]
struct Calls(Arc<Mutex<Vec<Call>>>);

impl Calls {
    fn callback(&self) -> impl FnMut(Vec<String>) + Send + 'static {
        let calls = Arc::clone(&self.0);
        move |paths| calls.lock().unwrap().push((Instant::now(), paths))
    }

    fn all(&self) -> Vec<Call> {
        self.0.lock().unwrap().clone()
    }

    fn paths(&self) -> Vec<Vec<String>> {
        self.all().into_iter().map(|(_, p)| p).collect()
    }

    fn seen(&self, path: &str) -> bool {
        self.paths().iter().flatten().any(|p| p == path)
    }

    /// Waits up to `limit` for `path` to be reported.
    fn wait_for(&self, path: &str, limit: Duration) -> bool {
        let end = Instant::now() + limit;
        while Instant::now() < end {
            if self.seen(path) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        self.seen(path)
    }
}

/// How long to wait for a report that should come. Long, for slow CI machines.
const PATIENCE: Duration = Duration::from_secs(20);
/// Time for the system watcher to settle after start, as Go's tests allow.
const SETTLE: Duration = Duration::from_millis(500);

fn start(dir: &TempDir, paths: &[&str], ignore: Vec<String>, debounce_ms: u64) -> (Running, Calls) {
    let calls = Calls::default();
    let w = Watcher::new(
        &dir.0,
        &owned(paths),
        &ignore,
        Duration::from_millis(debounce_ms),
    )
    .unwrap();
    let running = w.start(calls.callback()).unwrap();
    std::thread::sleep(SETTLE);
    (running, calls)
}

/// Writes a marker file, waits for it, then returns the reported paths relative to the
/// folder (marker removed), so tests can say exactly what else came.
fn reported_until_marker(dir: &TempDir, calls: &Calls) -> Vec<String> {
    dir.write("zz-marker.txt", "m");
    let marker = dir.join("zz-marker.txt");
    assert!(
        calls.wait_for(&marker, PATIENCE),
        "watcher stopped reporting"
    );
    let mut out: Vec<String> = calls
        .paths()
        .into_iter()
        .flatten()
        .filter(|p| *p != marker)
        .map(|p| gorel::rel(&dir.0, &p).unwrap().replace(SEPARATOR, "/"))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Go: TestShouldIgnoreMatchesPythonRules
#[test]
fn should_ignore_matches_python_rules() {
    let dir = TempDir::new();
    let w = Watcher::new(
        &dir.0,
        &owned(&["."]),
        &default_ignore(),
        Duration::from_millis(1),
    )
    .unwrap();
    let ab_log = gopath::join(Style::NATIVE, "a", "b.log");
    let cases = [
        ("src/app.py", false),
        ("src/app.pyc", true), // fnmatch '*' crosses '/'
        (ab_log.as_str(), true),
        (".git/HEAD", true),
        (".orchestra/events.jsonl", true),
        ("node_modules/x/index.js", true),
        ("dist", true),       // "dist/*" prefix rule
        (".gitignore", true), // Python quirk: ".git/*" also matches the ".git" prefix
        ("docs/build.md", false),
    ];
    for (rel, want) in cases {
        assert_eq!(w.should_ignore(rel), want, "should_ignore({rel:?})");
    }
}

/// Go: TestShouldIgnoreMatchesPythonRules (extra cases measured with Go on Windows, where
/// patterns and paths are lowercased first; non-ASCII outside a class never matches).
#[cfg(windows)]
#[test]
fn should_ignore_lowercases_like_go_on_windows() {
    let dir = TempDir::new();
    let ignore = owned(&[
        "SRC/*.PY", "[A-Z]x", "İx", "Ꟁy", "ẞz", "dist/*", r"a\b", "Kelvin", "ΣΑΣ",
    ]);
    let w = Watcher::new(&dir.0, &owned(&["."]), &ignore, Duration::from_millis(1)).unwrap();
    let cases = [
        ("src/A.py", true),
        ("SRC/a.PY", true),
        ("qx", true),
        ("Qx", true),
        ("İx", true),
        ("ix", true),
        ("i\u{307}x", false),
        ("Ꟁy", false),
        ("ꟁy", false),
        ("ẞz", false),
        ("ßz", false),
        ("distX", true),
        ("DIST", true),
        ("a/b", true),
        (r"A\B", true),
        ("kelvin", true),
        ("\u{212A}elvin", true),
        ("σας", false),
        ("ΣΑΣ", false),
        ("σασ", false),
    ];
    for (rel, want) in cases {
        assert_eq!(w.should_ignore(rel), want, "should_ignore({rel:?})");
    }
}

/// Go: TestShouldIgnoreMatchesPythonRules (extra cases: Go's `normalize` only lowercases
/// on Windows, so elsewhere case matters; backslashes still become `/`).
#[cfg(not(windows))]
#[test]
fn should_ignore_keeps_case_off_windows() {
    let dir = TempDir::new();
    let ignore = owned(&["SRC/*.PY", "[A-Z]x", r"a\b"]);
    let w = Watcher::new(&dir.0, &owned(&["."]), &ignore, Duration::from_millis(1)).unwrap();
    let cases = [
        ("src/A.py", false),
        ("SRC/a.PY", true),
        ("qx", false),
        ("Qx", true),
        ("a/b", true),
        (r"a\b", true),
    ];
    for (rel, want) in cases {
        assert_eq!(w.should_ignore(rel), want, "should_ignore({rel:?})");
    }
}

/// Go: TestTranslateCharacterClasses (extra case: Go's `New` panics on a pattern its
/// regexp package can't compile; Rust returns that message).
#[test]
fn new_refuses_a_pattern_go_cannot_compile() {
    let err = Watcher::new(".", &owned(&["."]), &owned(&["[z-a]"]), Duration::ZERO).unwrap_err();
    assert_eq!(
        err.to_string(),
        "regexp: Compile(`^(?s:[z-a])$`): error parsing regexp: invalid character class range: `z-a`"
    );
}

/// Go: TestReportsChangedFilesAfterDebounceAndSkipsIgnored (Go's `New`: the root made
/// absolute, watch paths joined to it and cleaned).
#[test]
fn new_makes_paths_absolute_and_clean() {
    let dir = TempDir::new();
    let w = Watcher::new(&dir.0, &owned(&[".", "src/../lib/"]), &[], Duration::ZERO).unwrap();
    assert_eq!(w.root(), dir.0);
    assert_eq!(w.paths(), [dir.0.clone(), dir.join("lib")]);
}

/// Go: TestReportsChangedFilesAfterDebounceAndSkipsIgnored
#[test]
fn reports_changed_files_after_debounce_and_skips_ignored() {
    let dir = TempDir::new();
    dir.mkdir("src");
    let (running, calls) = start(&dir, &["."], default_ignore(), 200);

    dir.write("src/a.py", "x");
    dir.write("debug.log", "x");
    dir.mkdir("newdir");
    std::thread::sleep(Duration::from_millis(300)); // let the new directory be added
    dir.write("newdir/b.py", "x");

    let end = Instant::now() + PATIENCE;
    while Instant::now() < end {
        if calls.seen(&dir.join("src/a.py")) && calls.seen(&dir.join("newdir/b.py")) {
            assert!(
                !calls.seen(&dir.join("debug.log")),
                "ignored file was reported"
            );
            running.stop();
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("changes not reported, got {:?}", calls.paths());
}

/// Go: TestReportsChangedFilesAfterDebounceAndSkipsIgnored (extra: Go delivered
/// `["B" "a-b" "a\\b"]` in one call: sorted by bytes, not by path parts).
#[test]
fn paths_come_sorted_by_bytes_in_one_call() {
    let dir = TempDir::new();
    dir.mkdir("a");
    let (running, calls) = start(&dir, &["."], vec![], 1500);
    dir.write("a-b", "y");
    dir.write("a/b", "y");
    dir.write("B", "y");
    assert!(calls.wait_for(&dir.join("B"), PATIENCE));
    std::thread::sleep(Duration::from_millis(300));
    running.stop();
    let want = vec![dir.join("B"), dir.join("a-b"), dir.join("a/b")];
    assert_eq!(calls.paths(), vec![want]);
}

/// Go: TestReportsChangedFilesAfterDebounceAndSkipsIgnored (extra: Go's timer restarts on
/// every accepted change, so steady changes are held back until they stop).
#[test]
fn every_change_restarts_the_debounce() {
    let dir = TempDir::new();
    let (running, calls) = start(&dir, &["."], vec![], 2000);
    dir.write("first.txt", "x");
    let until = Instant::now() + Duration::from_millis(4500);
    let mut n = 0;
    let mut last_write = Instant::now();
    while Instant::now() < until {
        dir.write("busy.txt", &n.to_string());
        last_write = Instant::now();
        n += 1;
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(calls.wait_for(&dir.join("busy.txt"), PATIENCE));
    running.stop();
    let all = calls.all();
    let (when, paths) = &all[0];
    assert!(
        *when >= last_write,
        "reported {:?} before the changes stopped",
        paths
    );
    assert_eq!(paths, &vec![dir.join("busy.txt"), dir.join("first.txt")]);
}

/// Go: TestReportsChangedFilesAfterDebounceAndSkipsIgnored (extra: Go reported a removed
/// file, both names of a rename, and a removed folder with its file).
#[test]
fn removed_and_renamed_files_are_reported() {
    let dir = TempDir::new();
    dir.write("f.txt", "x");
    dir.write("old.txt", "x");
    dir.mkdir("d");
    dir.write("d/x.txt", "y");
    let (running, calls) = start(&dir, &["."], vec![], 200);
    fs::remove_file(dir.join("f.txt")).unwrap();
    fs::rename(dir.join("old.txt"), dir.join("new.txt")).unwrap();
    fs::remove_dir_all(dir.join("d")).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let got = reported_until_marker(&dir, &calls);
    running.stop();
    assert_eq!(got, ["d", "d/x.txt", "f.txt", "new.txt", "old.txt"]);
}

/// Go: TestReportsChangedFilesAfterDebounceAndSkipsIgnored (extra: Go never watches a
/// folder its walk skips, so with the pattern `build`, files inside `build/` are not
/// reported even though `build/a.txt` itself doesn't match. Go reported only `c.txt`.)
#[test]
fn nothing_under_a_skipped_folder_is_reported() {
    let dir = TempDir::new();
    dir.mkdir("build/sub");
    let (running, calls) = start(&dir, &["."], owned(&["build"]), 200);
    dir.write("build/a.txt", "x");
    dir.write("build/sub/b.txt", "x");
    dir.write("c.txt", "x");
    std::thread::sleep(Duration::from_millis(500));
    let got = reported_until_marker(&dir, &calls);
    running.stop();
    assert_eq!(got, ["c.txt"]);
}

/// Go: TestReportsChangedFilesAfterDebounceAndSkipsIgnored (extra: a single watched file
/// is watched through its folder; Go reported only `f.txt`, not its neighbor).
#[test]
fn a_single_watched_file_ignores_its_neighbors() {
    let dir = TempDir::new();
    dir.write("f.txt", "x");
    let (running, calls) = start(&dir, &["f.txt", "zz-marker.txt"], vec![], 200);
    dir.write("f.txt", "yy");
    dir.write("other.txt", "yy");
    std::thread::sleep(Duration::from_millis(500));
    let got = reported_until_marker(&dir, &calls);
    running.stop();
    assert_eq!(got, ["f.txt"]);
}

/// Go: TestReportsChangedFilesAfterDebounceAndSkipsIgnored (extra: a single watched file
/// whose folder a recursive root already covers gets no second, non-recursive watch, so
/// `notify` never replaces the recursive one).
#[test]
fn a_file_under_a_recursive_root_adds_no_second_watch() {
    let root = |path: &str, kind| Root {
        path: path.to_owned(),
        kind,
    };
    let s = SEPARATOR;
    let top = format!("{s}p");
    let roots = [
        root(&format!("{top}{s}src{s}f.txt"), RootKind::File),
        root(&top, RootKind::Dir),
        root(&format!("{top}{s}README"), RootKind::File),
        root(&format!("{s}other{s}g.txt"), RootKind::File),
    ];
    let plan = watch_plan(&roots);
    let want: BTreeMap<String, bool> = [(top.clone(), true), (format!("{s}other"), false)]
        .into_iter()
        .collect();
    assert_eq!(plan, want);
}

/// Go: TestReportsChangedFilesAfterDebounceAndSkipsIgnored (extra: with `.` and a file
/// below it both watched, changes anywhere under the root are still reported).
#[test]
fn a_root_and_a_file_below_it_both_work() {
    let dir = TempDir::new();
    dir.mkdir("src/deep");
    dir.write("src/f.txt", "x");
    let (running, calls) = start(&dir, &["src/f.txt", "."], vec![], 200);
    dir.write("src/f.txt", "yy");
    dir.write("src/deep/g.txt", "yy");
    std::thread::sleep(Duration::from_millis(500));
    let got = reported_until_marker(&dir, &calls);
    running.stop();
    assert_eq!(got, ["src/deep/g.txt", "src/f.txt"]);
}

/// Go: TestReportsChangedFilesAfterDebounceAndSkipsIgnored (extra: Go drops `Chmod`
/// events. On Linux a permission change is only that. Not run on macOS: FSEvents may add
/// earlier flags (such as "created") to a later event for the same file, see PORTING.)
#[cfg(target_os = "linux")]
#[test]
fn a_permission_change_is_not_reported() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new();
    dir.write("f.txt", "x");
    let (running, calls) = start(&dir, &["."], vec![], 200);
    fs::set_permissions(dir.join("f.txt"), fs::Permissions::from_mode(0o444)).unwrap();
    std::thread::sleep(Duration::from_millis(800));
    let got = reported_until_marker(&dir, &calls);
    running.stop();
    assert!(got.is_empty(), "got {got:?}");
}

/// Go: TestReportsChangedFilesAfterDebounceAndSkipsIgnored (extra: an attribute-only
/// change on Windows. Go's fsnotify doesn't ask Windows for attribute changes and
/// reported nothing; `notify` does, and Windows calls it a plain modification, so Rust
/// reports the file. Approved difference, listed in PORTING.)
#[cfg(windows)]
#[test]
fn an_attribute_change_is_reported_on_windows_unlike_go() {
    let dir = TempDir::new();
    dir.write("f.txt", "x");
    let (running, calls) = start(&dir, &["."], vec![], 200);
    let mut perms = fs::metadata(dir.join("f.txt")).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(dir.join("f.txt"), perms.clone()).unwrap();
    std::thread::sleep(Duration::from_millis(800));
    let got = reported_until_marker(&dir, &calls);
    running.stop();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    fs::set_permissions(dir.join("f.txt"), perms).unwrap();
    assert_eq!(got, ["f.txt"]);
}

/// Go: TestReportsChangedFilesAfterDebounceAndSkipsIgnored (extra: the event kinds Go
/// would see as `Chmod` are dropped; every other kind is kept, all paths of a rename too).
#[test]
fn chmod_like_events_are_dropped() {
    let dir = TempDir::new();
    let w = Watcher::new(&dir.0, &owned(&["."]), &[], Duration::ZERO).unwrap();
    let inner = Inner {
        roots: vec![Root {
            path: dir.0.clone(),
            kind: RootKind::Dir,
        }],
        settings: w,
        canonical: vec![],
    };
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    let event = |kind| Event::new(kind).add_path(a.clone().into());
    let dropped = [
        EventKind::Access(AccessKind::Any),
        EventKind::Modify(ModifyKind::Metadata(MetadataKind::Permissions)),
        EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)),
    ];
    for kind in dropped {
        assert!(inner.changed_paths(&event(kind)).is_empty(), "{kind:?}");
    }
    let kept = [
        EventKind::Any,
        EventKind::Create(CreateKind::File),
        EventKind::Remove(RemoveKind::Any),
        EventKind::Modify(ModifyKind::Any),
        EventKind::Modify(ModifyKind::Data(DataChange::Content)),
    ];
    for kind in kept {
        assert_eq!(
            inner.changed_paths(&event(kind)),
            std::slice::from_ref(&a),
            "{kind:?}"
        );
    }
    let rename = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
        .add_path(a.clone().into())
        .add_path(b.clone().into());
    assert_eq!(inner.changed_paths(&rename), [a, b]);
}

/// Go: TestReportsChangedFilesAfterDebounceAndSkipsIgnored (extra: a panicking callback
/// doesn't stop the watcher; Go recovers it).
#[test]
fn a_panicking_callback_does_not_stop_the_watcher() {
    let dir = TempDir::new();
    let calls = Calls::default();
    let mut record = calls.callback();
    let mut first = true;
    let w = Watcher::new(&dir.0, &owned(&["."]), &[], Duration::from_millis(200)).unwrap();
    let running = w
        .start(move |paths| {
            if std::mem::take(&mut first) {
                panic!("callback failure (expected by this test)");
            }
            record(paths);
        })
        .unwrap();
    std::thread::sleep(SETTLE);
    dir.write("one.txt", "x");
    std::thread::sleep(Duration::from_millis(1500));
    dir.write("two.txt", "x");
    assert!(calls.wait_for(&dir.join("two.txt"), PATIENCE));
    running.stop();
}

/// Go: TestReportsChangedFilesAfterDebounceAndSkipsIgnored (extra: Go's `Stop` ends the
/// loop without delivering changes still waiting for the debounce).
#[test]
fn stop_drops_changes_still_waiting() {
    let dir = TempDir::new();
    let (running, calls) = start(&dir, &["."], vec![], 3000);
    dir.write("late.txt", "x");
    std::thread::sleep(Duration::from_millis(500));
    let begun = Instant::now();
    running.stop();
    assert!(
        begun.elapsed() < Duration::from_secs(2),
        "stop waited for the debounce"
    );
    std::thread::sleep(Duration::from_millis(3500));
    assert!(calls.paths().is_empty(), "got {:?}", calls.paths());
}

/// Go: TestReportsChangedFilesAfterDebounceAndSkipsIgnored (extra: a missing watch path
/// is skipped, as Go's `addTree` does, and the rest still works).
#[test]
fn a_missing_watch_path_is_skipped() {
    let dir = TempDir::new();
    let (running, calls) = start(&dir, &["missing", "."], vec![], 200);
    dir.write("here.txt", "x");
    std::thread::sleep(Duration::from_millis(500));
    let got = reported_until_marker(&dir, &calls);
    running.stop();
    assert_eq!(got, ["here.txt"]);
}

/// Go: TestReportsChangedFilesAfterDebounceAndSkipsIgnored (extra: Go reports paths as
/// built from the root it was given. macOS reports real paths (`/private/var/…` for the
/// temporary folder `/var/…`); Rust must still report them under the given root.)
#[cfg(unix)]
#[test]
fn paths_stay_under_a_root_reached_through_a_link() {
    let dir = TempDir::new();
    dir.mkdir("real/project");
    std::os::unix::fs::symlink(dir.join("real"), dir.join("link")).unwrap();
    let root = dir.join("link/project");
    let calls = Calls::default();
    let w = Watcher::new(&root, &owned(&["."]), &[], Duration::from_millis(200)).unwrap();
    let running = w.start(calls.callback()).unwrap();
    std::thread::sleep(SETTLE);
    fs::write(gopath::join(Style::NATIVE, &root, "a.txt"), "x").unwrap();
    let want = gopath::join(Style::NATIVE, &root, "a.txt");
    assert!(calls.wait_for(&want, PATIENCE), "got {:?}", calls.paths());
    running.stop();
}

/// Go: TestReportsChangedFilesAfterDebounceAndSkipsIgnored (extra: Go's `filepath.Rel`,
/// measured on Windows; Linux and macOS cases from Go's documented examples).
#[test]
fn rel_matches_gos_filepath_rel() {
    let win = [
        (r"C:\a", r"C:\a\b\c", Some(r"b\c")),
        (r"C:\a", r"C:\a", Some(".")),
        (r"C:\a\b", r"C:\a\c", Some(r"..\c")),
        (r"C:\A", r"c:\a\x", Some("x")),
        (r"C:\a", r"D:\a\x", None),
        (r"C:\a", r"C:\ab", Some(r"..\ab")),
        (r"C:\", r"C:\x\y", Some(r"x\y")),
        (r"C:\ΣA", r"C:\ςa\z", Some("z")),
    ];
    for (base, targ, want) in win {
        assert_eq!(
            gorel::rel_in(Style::Windows, base, targ).as_deref(),
            want,
            "{base} {targ}"
        );
    }
    let unix = [
        ("/a", "/a/b/c", Some("b/c")),
        ("/a", "/b/c", Some("../b/c")),
        ("/a", "./b/c", None),
        ("/A", "/a/x", Some("../a/x")),
    ];
    for (base, targ, want) in unix {
        assert_eq!(
            gorel::rel_in(Style::Unix, base, targ).as_deref(),
            want,
            "{base} {targ}"
        );
    }
}
