//! The system's own window for choosing a folder.
//!
//! The page of Orchestra runs in a browser, which never tells a page where a folder is. The
//! server runs on the same computer, so it opens the window instead.

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;

/// The window's title.
#[cfg_attr(windows, allow(dead_code, reason = "Windows has it as UTF-16"))]
const TITLE: &str = "Open a project";

/// Whether the user of this program would see such a window: there is one on this system, and
/// the program wasn't started over SSH, where it would open unseen on the other computer.
#[must_use]
pub fn can_pick_folder() -> bool {
    can_show(&|name| std::env::var_os(name))
}

fn can_show(env: &dyn Fn(&str) -> Option<OsString>) -> bool {
    let set = |name: &str| env(name).is_some_and(|value| !value.is_empty());
    let remote = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
        .into_iter()
        .any(set);
    #[cfg(windows)]
    {
        !remote
    }
    #[cfg(unix)]
    {
        !remote && unix::program(&set).is_some()
    }
}

/// Opens the window in front of the others and waits until the user has chosen a folder, or
/// closed it (`None`).
///
/// # Errors
///
/// The system couldn't open the window, or the folder has no place in the file system.
pub fn pick_folder() -> io::Result<Option<PathBuf>> {
    #[cfg(windows)]
    {
        windows::pick_folder()
    }
    #[cfg(unix)]
    {
        unix::pick_folder()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(vars: &'static [(&'static str, &'static str)]) -> bool {
        can_show(&|name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        })
    }

    /// Over SSH the window would open on the other computer, where nobody sees it.
    #[test]
    fn no_window_over_ssh() {
        for vars in [
            &[
                ("SSH_CONNECTION", "10.0.0.2 1 10.0.0.1 22"),
                ("DISPLAY", ":0"),
            ][..],
            &[("SSH_CLIENT", "10.0.0.2 1 22"), ("DISPLAY", ":0")],
            &[("SSH_TTY", "/dev/pts/1"), ("DISPLAY", ":0")],
        ] {
            assert!(!with(vars), "{vars:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_always_has_one() {
        assert!(with(&[]));
        assert!(with(&[("SSH_CONNECTION", "")]));
    }
}
