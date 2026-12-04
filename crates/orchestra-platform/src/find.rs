//! Finds a program to run the way Go's `exec.LookPath` does (Go: `runner.Resolve`, and
//! `os/exec/lp_windows.go` and `lp_unix.go` in Go 1.27.2), and checks the arguments
//! passed to a Windows `.cmd` or `.bat` file.
//!
//! A program is never taken from the current folder, which is usually the project: Go
//! refuses those (`exec.ErrDot`), and `Resolve` then reports nothing found. On Windows,
//! if the current folder has the program and `PATH` has a different file of the same
//! name, Go refuses the program altogether, and so does this.

#[cfg(all(test, unix))]
mod unix_tests;
#[cfg(windows)]
mod windows;

use std::error::Error;
use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::gopath::{self, Style};
use crate::text::go_quote;

/// The environment that [`resolve`] reads, passed in so tests can choose it.
#[derive(Debug, Default, Clone)]
struct Env {
    /// `PATH`.
    path: String,
    /// `PATHEXT`.
    #[cfg(windows)]
    path_ext: String,
    /// Whether `NoDefaultCurrentDirectoryInExePath` is set (Windows): then the current
    /// folder isn't looked at all.
    #[cfg(windows)]
    skip_current_folder: bool,
}

impl Env {
    /// Only `PATH`, with every other setting off.
    #[cfg(test)]
    fn with_path(path: &str) -> Self {
        Self {
            path: path.to_owned(),
            #[cfg(windows)]
            path_ext: String::new(),
            #[cfg(windows)]
            skip_current_folder: false,
        }
    }

    fn from_process() -> Self {
        let var =
            |name: &str| std::env::var_os(name).map(|value| value.to_string_lossy().into_owned());
        Self {
            path: var("PATH").unwrap_or_default(),
            #[cfg(windows)]
            path_ext: var("PATHEXT").unwrap_or_default(),
            #[cfg(windows)]
            skip_current_folder: var("NoDefaultCurrentDirectoryInExePath").is_some(),
        }
    }
}

/// The path of program `name`, as Go's `runner.Resolve` finds it, or `None`. A `name`
/// with a separator (or a drive, on Windows) is checked as given. Otherwise each `PATH`
/// folder is searched, trying each `PATHEXT` extension on Windows. Programs reached
/// through the current folder, or a relative `PATH` entry, are never returned.
///
/// Text that isn't valid Unicode in `PATH` or `PATHEXT` can't match any file here; Go
/// would still search those parts (see PORTING.md).
#[must_use]
pub fn resolve(name: &str) -> Option<PathBuf> {
    resolve_with(name, &Env::from_process(), Path::new(""))
}

/// [`resolve`] with the environment and current folder passed in. Relative paths are
/// checked inside `current`; an empty `current` means the process's own.
fn resolve_with(name: &str, env: &Env, current: &Path) -> Option<PathBuf> {
    if matches!(name, "" | "." | "..") {
        return None;
    }
    #[cfg(windows)]
    let found = look_windows(name, env, current);
    #[cfg(unix)]
    let found = look_unix(name, env, current);
    found.map(PathBuf::from)
}

/// Go's `pathExt`: the lowercased `PATHEXT` extensions, each starting with `.`.
#[cfg(windows)]
fn path_exts(path_ext: &str) -> Vec<String> {
    if path_ext.is_empty() {
        return [".com", ".exe", ".bat", ".cmd"].map(str::to_owned).to_vec();
    }
    path_ext
        .to_lowercase()
        .split(';')
        .filter(|ext| !ext.is_empty())
        .map(|ext| {
            if ext.starts_with('.') {
                ext.to_owned()
            } else {
                format!(".{ext}")
            }
        })
        .collect()
}

/// Go's Windows `lookPathExts`, keeping only the result that `Resolve` uses.
#[cfg(windows)]
fn look_windows(name: &str, env: &Env, current: &Path) -> Option<String> {
    let style = Style::Windows;
    let exts = path_exts(&env.path_ext);
    if name.contains([':', '\\', '/']) {
        return find_windows(name, &exts, current);
    }
    // A program found in the current folder. Go remembers it as an error (ErrDot).
    let mut dot = None;
    if !env.skip_current_folder {
        dot = find_windows(&gopath::join(style, ".", name), &exts, current);
    }
    for dir in gopath::split_list(style, &env.path) {
        if dir.is_empty() {
            continue; // Like PowerShell.
        }
        let Some(found) = find_windows(&gopath::join(style, &dir, name), &exts, current) else {
            continue;
        };
        if let Some(dot) = &dot {
            // The one in the current folder is only fine if it is this very file.
            if !windows::same_file(&current.join(dot), &current.join(&found)) {
                return None;
            }
        }
        if !gopath::is_abs(style, &found) {
            if dot.is_none() {
                dot = Some(found);
            }
            continue;
        }
        return Some(found);
    }
    None
}

/// Go's Windows `findExecutable`: `file` as it is if it has an extension, then with each
/// of `exts`.
#[cfg(windows)]
fn find_windows(file: &str, exts: &[String], current: &Path) -> Option<String> {
    let usable = |f: &str| std::fs::metadata(current.join(f)).is_ok_and(|meta| !meta.is_dir());
    if exts.is_empty() {
        return usable(file).then(|| file.to_owned());
    }
    if has_ext(file) && usable(file) {
        return Some(file.to_owned());
    }
    exts.iter()
        .map(|ext| format!("{file}{ext}"))
        .find(|f| usable(f))
}

/// Go's Windows `hasExt`: a `.` after the last separator or drive colon.
#[cfg(windows)]
fn has_ext(file: &str) -> bool {
    match file.rfind('.') {
        Some(dot) => file.rfind([':', '\\', '/']).is_none_or(|sep| sep < dot),
        None => false,
    }
}

/// Go's Unix `lookPath`, keeping only the result that `Resolve` uses.
#[cfg(unix)]
fn look_unix(name: &str, env: &Env, current: &Path) -> Option<String> {
    let style = Style::Unix;
    if name.contains('/') {
        return is_executable(&current.join(name)).then(|| name.to_owned());
    }
    for dir in gopath::split_list(style, &env.path) {
        // An empty entry means the current folder, as in shells.
        let dir = if dir.is_empty() { "." } else { dir.as_str() };
        let path = gopath::join(style, dir, name);
        if is_executable(&current.join(&path)) {
            // Go refuses a program found through a relative entry (ErrDot), and stops.
            return gopath::is_abs(style, &path).then_some(path);
        }
    }
    None
}

/// Go's Unix `findExecutable`: a file (not a folder) that we may run. It asks the system
/// (`faccessat` with `AT_EACCESS`), and only falls back to the permission bits where that
/// call is missing or blocked.
#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    use rustix::fs::{Access, AtFlags, CWD, accessat};
    use rustix::io::Errno;

    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if meta.is_dir() {
        return false;
    }
    match accessat(CWD, path, Access::EXEC_OK, AtFlags::EACCESS) {
        Ok(()) => true,
        Err(Errno::NOSYS | Errno::PERM) => meta.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}

/// Characters that `cmd.exe` treats as syntax (Go: `cmdUnsafe`). npm installs agent CLIs
/// as `.cmd` files, which Windows runs through `cmd.exe`, so their arguments must not
/// contain these. Text such as prompts goes on stdin instead.
const CMD_UNSAFE: [char; 10] = ['&', '|', '<', '>', '^', '%', '"', '!', '\r', '\n'];

/// An argument to a `.cmd` or `.bat` file that `cmd.exe` would read as syntax (Go:
/// `ErrUnsafeShimArgument`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsafeShimArgument {
    argument: String,
    program: String,
}

impl fmt::Display for UnsafeShimArgument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "refusing to pass {} to {}: argument would be interpreted by cmd.exe; send text \
             like this on stdin instead",
            go_quote(&self.argument),
            self.program
        )
    }
}

impl Error for UnsafeShimArgument {}

/// `path` as Windows opens it (Go: `openedName`). Windows drops trailing spaces, dots and
/// "." segments, so "tool.cmd ", "tool.cmd." and "tool.cmd/." all run tool.cmd through
/// `cmd.exe`. Cleaning and trimming repeat until nothing changes, because each can
/// uncover more of the other ("tool.cmd ./."). Like Go, this runs on every system.
fn opened_name(style: Style, path: &str) -> String {
    let mut path = path.to_owned();
    loop {
        let next = gopath::clean(style, &path)
            .trim_end_matches([' ', '.'])
            .to_owned();
        if next == path {
            return path;
        }
        path = next;
    }
}

/// Refuses arguments that `cmd.exe` would read as syntax when `program` opens a `.cmd`
/// or `.bat` file (Go: the check in `runner.StartStream`), judged by the name Windows
/// opens: see [`opened_name`]. Like Go, this checks on every system, and any other
/// program is never refused. The error names the file that is opened.
///
/// # Errors
///
/// [`UnsafeShimArgument`] for the first argument that isn't safe.
pub fn check_shim_arguments<S: AsRef<OsStr>>(
    program: &Path,
    arguments: &[S],
) -> Result<(), UnsafeShimArgument> {
    let style = Style::NATIVE;
    let program = opened_name(style, &program.to_string_lossy());
    let ext = gopath::ext(style, &program).to_lowercase();
    if ext != ".cmd" && ext != ".bat" {
        return Ok(());
    }
    for argument in arguments {
        let argument = argument.as_ref().to_string_lossy();
        if argument.contains(CMD_UNSAFE) {
            return Err(UnsafeShimArgument {
                argument: argument.into_owned(),
                program: gopath::base(style, &program),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A temporary folder that is removed afterwards.
    pub(super) struct TempDir(pub(super) PathBuf);

    impl TempDir {
        pub(super) fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("orchestra-find-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        pub(super) fn file(&self, name: &str, text: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            }
            path
        }

        pub(super) fn path(&self, name: &str) -> String {
            self.0.join(name).to_string_lossy().into_owned()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Go: `validateLookPath`.
    #[test]
    fn empty_and_dot_names_are_never_found() {
        let env = Env::with_path(&std::env::var("PATH").unwrap_or_default());
        for name in ["", ".", ".."] {
            assert_eq!(resolve_with(name, &env, Path::new("")), None, "{name:?}");
        }
    }

    /// Go: `TestStreamRefusesUnsafeArgumentsToCmdShims`. The expected messages use Go's
    /// `%q`.
    #[test]
    fn cmd_files_refuse_arguments_cmd_exe_would_read() {
        let shim = Path::new("tools").join("agent.CMD");
        for (argument, quoted) in [
            ("a&b", r#""a&b""#),
            ("100%", r#""100%""#),
            ("say \"hi\"", r#""say \"hi\"""#),
            ("line\nbreak", r#""line\nbreak""#),
            ("fine!", r#""fine!""#),
        ] {
            let err = check_shim_arguments(&shim, &["--ok", argument]).unwrap_err();
            assert_eq!(
                err.to_string(),
                format!(
                    "refusing to pass {quoted} to agent.CMD: argument would be interpreted by \
                     cmd.exe; send text like this on stdin instead"
                )
            );
        }
        let batch = Path::new("run.bat");
        assert!(check_shim_arguments(batch, &["a|b"]).is_err());
        assert!(check_shim_arguments(&shim, &["--model", "x-1", "plain words"]).is_ok());
        let exe = Path::new("agent.exe");
        assert!(check_shim_arguments(exe, &["a&b", "100%"]).is_ok());
    }

    /// `~` in the test tables below stands for a backslash, so none has to be escaped.
    fn backslashes(text: &str) -> String {
        text.replace('~', &char::from(0x5c).to_string())
    }

    /// Go: `openedName`, with both systems' path rules. The expected names were printed
    /// by Go 1.27.2 on Windows and on Linux. Each case must also end the loop.
    #[test]
    fn opened_name_matches_go() {
        for (path, windows, unix) in [
            ("tool.cmd ", "tool.cmd", "tool.cmd"),
            ("tool.cmd.", "tool.cmd", "tool.cmd"),
            ("TOOL.CMD . .", "TOOL.CMD", "TOOL.CMD"),
            ("tool.bat  ", "tool.bat", "tool.bat"),
            ("tool.cmd~.", "tool.cmd", "tool.cmd~"),
            ("tool.cmd~.~.", "tool.cmd", "tool.cmd~.~"),
            ("tool.cmd/./.", "tool.cmd", "tool.cmd"),
            ("tool.cmd .~.", "tool.cmd", "tool.cmd .~"),
            ("", "", ""),
            (".", "", ""),
            ("..", "", ""),
            (" . ", "", ""),
            ("...", "", ""),
            (" ", "", ""),
            ("C:~", "C:~", "C:~"),
            ("C:~ .", "C:~", "C:~"),
            ("~~.", "~~", "~~"),
            ("a~..~b.cmd.", "b.cmd", "a~..~b.cmd"),
            ("dir~tool.cmd ./.", "dir~tool.cmd", "dir~tool.cmd"),
            ("/", "~", "/"),
            ("/ .", "~", "/"),
            ("a/ ./b.cmd . ", "a~ .~b.cmd", "a/ ./b.cmd"),
            ("C:", "C:", "C:"),
            ("C:.", "C:", "C:"),
            (
                "~~host~share~x.cmd.",
                "~~host~share~x.cmd",
                "~~host~share~x.cmd",
            ),
            ("../ .", "", ""),
            ("a/..", "", ""),
            ("x.cmd/.. ", "x.cmd", "x.cmd"),
        ] {
            let path = backslashes(path);
            let got = opened_name(Style::Windows, &path);
            assert_eq!(got, backslashes(windows), "Windows {path:?}");
            let got = opened_name(Style::Unix, &path);
            assert_eq!(got, backslashes(unix), "Unix {path:?}");
        }
    }

    /// Go: `TestStreamGuardSeesCmdShimsWithTrailingSpacesOrDots`. Windows drops trailing
    /// spaces, dots and "." segments, so each of these names runs a `.cmd` or `.bat` file.
    /// Go skips this test on other systems, where a backslash is part of the name.
    #[cfg(windows)]
    #[test]
    fn cmd_files_named_with_trailing_spaces_or_dots_refuse_arguments() {
        for (name, program) in [
            ("tool.cmd ", "tool.cmd"),
            ("tool.cmd.", "tool.cmd"),
            ("TOOL.CMD . .", "TOOL.CMD"),
            ("tool.bat  ", "tool.bat"),
            ("tool.cmd~.", "tool.cmd"),
            ("tool.cmd~.~.", "tool.cmd"),
            ("tool.cmd/./.", "tool.cmd"),
            ("tool.cmd .~.", "tool.cmd"),
        ] {
            // Joined by hand, as in Go: joining would clean the name.
            let shim = backslashes(&format!("tools~{name}"));
            let err = check_shim_arguments(Path::new(&shim), &["a&b"]);
            let Err(err) = err else {
                panic!("{name:?}: unsafe argument not refused");
            };
            assert_eq!(
                err.to_string(),
                format!(
                    "refusing to pass \"a&b\" to {program}: argument would be interpreted by \
                     cmd.exe; send text like this on stdin instead"
                ),
                "{name:?}"
            );
        }
    }
}
