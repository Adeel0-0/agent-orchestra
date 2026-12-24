//! `shortcut` (Go: `cmdShortcut` in `cmd/orchestra/packaging.go` and
//! `shortcut_{unix,windows}.go`): adds a launcher to the Start menu (Windows), the app menu
//! (Linux) or `~/Applications` (macOS) that opens the browser workspace.

use std::ffi::OsString;
use std::io;

use orchestra_platform::gopath::{self, Style};

use super::Io;
use super::args::Parsed;
use crate::core::bus::go_remove;
use crate::core::config::{PathError, is_not_exist, mkdir_all};
use crate::store::resolve_strict;
use crate::tools::goos::go_text;

pub(super) fn cmd_shortcut(p: &Parsed, io: &mut Io<'_>) -> i32 {
    let done = shortcut_path(|name| std::env::var_os(name)).and_then(|path| {
        if p.flag("remove") {
            remove(&path)
        } else {
            add(&path, io)
        }
    });
    match done {
        Ok(text) => {
            let _ = writeln!(io.out, "{text}");
            0
        }
        Err(err) => {
            let _ = writeln!(io.err, "orchestra shortcut: {err}");
            1
        }
    }
}

fn remove(path: &str) -> Result<String, String> {
    match go_remove(path) {
        Err(err) if !is_not_exist(&err) => Err(PathError::new("remove", path, err).to_string()),
        _ => Ok(format!("Removed {path}")),
    }
}

fn add(path: &str, io: &mut Io<'_>) -> Result<String, String> {
    let exe = this_program()
        .map_err(|err| format!("cannot find this program's path: {}", go_text(&err)))?;
    if temporary_build(&exe) {
        let _ = writeln!(
            io.err,
            "Warning: this orchestra was started with `go run` from a temporary folder ({exe}); \
             the shortcut will break when it is cleaned up. Install it first: go install ./cmd/orchestra"
        );
    }
    mkdir_all(&gopath::dir(Style::NATIVE, path)).map_err(|err| err.to_string())?;
    write_launcher(path, &exe)?;
    Ok(format!(
        "Added {path}\nIt opens the Orchestra workspace in your browser. Remove it with: orchestra shortcut --remove"
    ))
}

/// This program's file, with links resolved: the launcher must not depend on them.
fn this_program() -> io::Result<String> {
    let exe = std::env::current_exe()?;
    // Changing a path that isn't Unicode would name another program.
    let exe = exe
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "path is not valid Unicode"))?;
    resolve_strict(exe)
}

/// Whether `exe` was built by `go run`, which this program never is: kept as in Go.
fn temporary_build(exe: &str) -> bool {
    let slashed = if cfg!(windows) {
        exe.replace('\\', "/")
    } else {
        exe.to_owned()
    };
    slashed.to_lowercase().contains("/go-build")
}

/// The value of a variable as text, "" if it isn't set.
fn text(name: &str, value: Option<OsString>) -> Result<String, String> {
    value
        .unwrap_or_default()
        .into_string()
        .map_err(|_| format!("{name} is not valid Unicode"))
}

/// The current user's Start menu entry.
#[cfg(windows)]
fn shortcut_path(var: impl Fn(&str) -> Option<OsString>) -> Result<String, String> {
    let app_data = text("APPDATA", var("APPDATA"))?;
    if app_data.is_empty() {
        return Err("APPDATA is not set, so the Start menu folder is unknown".to_owned());
    }
    Ok(join(
        &app_data,
        &[
            "Microsoft",
            "Windows",
            "Start Menu",
            "Programs",
            "Agent Orchestra.lnk",
        ],
    ))
}

/// `~/Applications/Agent Orchestra.command` on macOS, and the user's applications folder
/// (XDG) elsewhere.
#[cfg(not(windows))]
fn shortcut_path(var: impl Fn(&str) -> Option<OsString>) -> Result<String, String> {
    let home = text("$HOME", var("HOME"))?;
    if home.is_empty() {
        return Err("$HOME is not defined".to_owned());
    }
    if cfg!(target_os = "macos") {
        return Ok(join(&home, &["Applications", "Agent Orchestra.command"]));
    }
    let mut data = text("$XDG_DATA_HOME", var("XDG_DATA_HOME"))?;
    if data.is_empty() {
        data = join(&home, &[".local", "share"]);
    }
    Ok(join(&data, &["applications", "agent-orchestra.desktop"]))
}

/// Go's `filepath.Join`, which also cleans the path.
fn join(folder: &str, names: &[&str]) -> String {
    names.iter().fold(folder.to_owned(), |path, name| {
        gopath::join(Style::NATIVE, &path, name)
    })
}

/// Creates a .lnk with the Windows Script Host. Paths arrive through environment variables,
/// never inside the script text, so no path can change what runs (Go: `shortcutScript`).
#[cfg(windows)]
const SHORTCUT_SCRIPT: &str = "$ErrorActionPreference = 'Stop'
$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:ORCHESTRA_LNK)
$s.TargetPath = $env:ORCHESTRA_EXE
$s.Arguments = 'ui'
$s.WorkingDirectory = $env:USERPROFILE
$s.Description = 'Agent Orchestra workspace'
$s.Save()";

#[cfg(windows)]
fn write_launcher(path: &str, exe: &str) -> Result<(), String> {
    let root = std::env::var_os("SystemRoot")
        .filter(|root| !root.is_empty())
        .unwrap_or_else(|| r"C:\Windows".into());
    let mut powershell = std::path::PathBuf::from(root);
    powershell.extend(["System32", "WindowsPowerShell", "v1.0", "powershell.exe"]);
    let failed =
        |why: &str, said: &str| format!("creating the shortcut failed: {why}: {}", said.trim());
    let ran = std::process::Command::new(powershell)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            SHORTCUT_SCRIPT,
        ])
        .env("ORCHESTRA_LNK", path)
        .env("ORCHESTRA_EXE", exe)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|err| failed(&go_text(&err), ""))?;
    if ran.status.success() {
        return Ok(());
    }
    let said = [ran.stdout, ran.stderr].concat();
    Err(failed(
        &crate::runner::exit_text(ran.status),
        &String::from_utf8_lossy(&said),
    ))
}

#[cfg(not(windows))]
fn write_launcher(path: &str, exe: &str) -> Result<(), String> {
    let (text, mode) = if cfg!(target_os = "macos") {
        (command_script(exe), 0o755)
    } else {
        (desktop_entry(exe), 0o644)
    };
    write_file(path, text.as_bytes(), mode).map_err(|err| err.to_string())
}

/// Go's `os.WriteFile` with `mode` for a new file.
#[cfg(not(windows))]
fn write_file(path: &str, data: &[u8], mode: u32) -> Result<(), PathError> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .open(path)
        .map_err(|err| PathError::new("open", path, err))?;
    file.write_all(data)
        .map_err(|err| PathError::new("write", path, err))
}

/// A freedesktop.org launcher. The Exec argument is quoted per the Desktop Entry spec
/// (backslash before `"`, `` ` ``, `$` and `\`), then string-escaped once more (Go:
/// `desktopEntry`).
#[cfg_attr(windows, allow(dead_code, reason = "tested on every system"))]
fn desktop_entry(exe: &str) -> String {
    let mut quoted = String::with_capacity(exe.len());
    for c in exe.chars() {
        if matches!(c, '\\' | '"' | '`' | '$') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    let exec = format!("\"{quoted}\" ui").replace('\\', r"\\");
    format!(
        "[Desktop Entry]\nType=Application\nName=Agent Orchestra\n\
         Comment=Coding agents workspace\nExec={exec}\nTerminal=true\nCategories=Development;\n"
    )
}

/// A macOS .command file: double-clicking it opens Terminal and runs it (Go:
/// `commandScript`).
#[cfg_attr(windows, allow(dead_code, reason = "tested on every system"))]
fn command_script(exe: &str) -> String {
    let quoted = exe.replace('\'', r"'\''");
    format!("#!/bin/sh\n# Agent Orchestra launcher (orchestra shortcut)\nexec '{quoted}' ui\n")
}

#[cfg(test)]
#[path = "shortcut_tests.rs"]
mod tests;
