//! The folder window of macOS and of Linux desktops, through their own programs. Every
//! argument is fixed, and nothing goes through a shell.

use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStringExt as _;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use super::TITLE;

/// A program that shows the window, and how to call it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Program {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Osascript,
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Zenity,
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Kdialog,
}

/// The program to use, if this is a desktop that has one. `set` says whether a variable has a
/// value.
#[cfg_attr(target_os = "macos", allow(unused_variables))]
pub(super) fn program(set: &dyn Fn(&str) -> bool) -> Option<Program> {
    #[cfg(target_os = "macos")]
    {
        Some(Program::Osascript)
    }
    #[cfg(not(target_os = "macos"))]
    {
        choice(set, &|name| crate::find::resolve(name).is_some())
    }
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
fn choice(set: &dyn Fn(&str) -> bool, has: &dyn Fn(&str) -> bool) -> Option<Program> {
    if !set("DISPLAY") && !set("WAYLAND_DISPLAY") {
        return None;
    }
    [("zenity", Program::Zenity), ("kdialog", Program::Kdialog)]
        .into_iter()
        .find_map(|(name, program)| has(name).then_some(program))
}

impl Program {
    fn command(self) -> Command {
        match self {
            Self::Osascript => {
                let mut command = Command::new("/usr/bin/osascript");
                // `activate` brings the window in front of the browser. No other program is
                // asked for anything, so macOS needs no permission for it.
                command.args([
                    "-e",
                    "activate",
                    "-e",
                    "POSIX path of (choose folder with prompt \"Open a project\")",
                ]);
                command
            }
            Self::Zenity => {
                let mut command = Command::new("zenity");
                command.args(["--file-selection", "--directory", "--title", TITLE]);
                command
            }
            Self::Kdialog => {
                let mut command = Command::new("kdialog");
                command.args(["--title", TITLE, "--getexistingdirectory"]);
                command
            }
        }
    }
}

/// The folder a program printed. All three end with 1 and print nothing when the user closed
/// the window.
fn chosen(output: Output) -> io::Result<Option<PathBuf>> {
    let mut path = output.stdout;
    if path.last() == Some(&b'\n') {
        path.pop();
    }
    if output.status.success() && !path.is_empty() {
        return Ok(Some(PathBuf::from(OsString::from_vec(path))));
    }
    let said = String::from_utf8_lossy(&output.stderr);
    // AppleScript: "User canceled. (-128)".
    if output.status.code() == Some(1) && path.is_empty() && !is_fault(&said) {
        return Ok(None);
    }
    Err(io::Error::other(format!(
        "the folder window failed: {}",
        said.lines().next().unwrap_or("no reason given")
    )))
}

/// AppleScript also ends with 1 for its own faults; GTK and Qt print warnings all the time.
fn is_fault(said: &str) -> bool {
    said.contains("execution error") && !said.contains("(-128)")
}

pub(super) fn pick_folder() -> io::Result<Option<PathBuf>> {
    let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    let program =
        program(&set).ok_or_else(|| io::Error::other("this system has no folder window"))?;
    chosen(program.command().stdin(Stdio::null()).output()?)
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt as _;
    use std::process::ExitStatus;

    use super::*;

    fn ended(code: i32, stdout: &str, stderr: &str) -> io::Result<Option<PathBuf>> {
        chosen(Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.into(),
            stderr: stderr.into(),
        })
    }

    #[test]
    fn a_desktop_needs_a_display_and_a_program() {
        let all = |_: &str| true;
        assert_eq!(choice(&|_| false, &all), None);
        assert_eq!(choice(&|_| true, &|_| false), None);
        assert_eq!(
            choice(&|name| name == "WAYLAND_DISPLAY", &all),
            Some(Program::Zenity)
        );
        assert_eq!(
            choice(&|name| name == "DISPLAY", &|name| name == "kdialog"),
            Some(Program::Kdialog)
        );
    }

    #[test]
    fn takes_the_folder_and_only_its_last_line_end() {
        assert_eq!(
            ended(0, "/home/a/my project\n", "").unwrap(),
            Some(PathBuf::from("/home/a/my project"))
        );
        assert_eq!(
            ended(0, "/home/a/odd\n\n", "Gtk-WARNING: x").unwrap(),
            Some(PathBuf::from("/home/a/odd\n"))
        );
    }

    #[test]
    fn a_closed_window_is_not_an_error() {
        assert_eq!(ended(1, "", "").unwrap(), None);
        assert_eq!(ended(1, "", "Gtk-WARNING: theme").unwrap(), None);
        let cancelled = "45:90: execution error: User canceled. (-128)";
        assert_eq!(ended(1, "", cancelled).unwrap(), None);
    }

    #[test]
    fn a_fault_says_why() {
        let refused = "1:9: execution error: Not authorized to send Apple events. (-1743)";
        let err = ended(1, "", refused).unwrap_err();
        assert!(err.to_string().contains("Not authorized"), "{err}");
        assert!(ended(255, "", "cannot open display").is_err());
    }
}
