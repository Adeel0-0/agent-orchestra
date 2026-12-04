//! File identity on Windows, for Go's `os.SameFile` on two `os.Lstat` results.
//!
//! This module calls Windows directly, so our own `unsafe` code is allowed here (owner,
//! 2026-12-03). Each `unsafe` block does one call and says why it is sound.
#![allow(unsafe_code)]

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
};

/// Whether two paths name the same file, a link being its own file (as Go's `Lstat`).
/// Anything that can't be read counts as different, as in Go.
pub(super) fn same_file(a: &Path, b: &Path) -> bool {
    match (file_id(a), file_id(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The volume serial number and file index of `path`, without following a link.
fn file_id(path: &Path) -> io::Result<(u32, u32, u32)> {
    let file: File = OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the file is open for the length of the call, and `info` is a writable
    // record of the type the call fills.
    let read = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut info) };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

#[cfg(test)]
mod tests {
    use super::super::tests::TempDir;
    use super::super::{Env, resolve_with};
    use super::*;
    use std::path::PathBuf;

    fn env(path: &str, path_ext: &str) -> Env {
        Env {
            path: path.to_owned(),
            path_ext: path_ext.to_owned(),
            skip_current_folder: false,
        }
    }

    const EXTS: &str = ".COM;.EXE;.BAT;.CMD";

    fn found(temp: &TempDir, name: &str) -> Option<PathBuf> {
        Some(PathBuf::from(temp.path(name)))
    }

    #[test]
    fn finds_a_cmd_file_through_path_ext() {
        let temp = TempDir::new("pathext");
        temp.file("bin\\agent.cmd", "");
        let bin = temp.path("bin");
        assert_eq!(
            resolve_with("agent", &env(&bin, EXTS), &temp.0),
            found(&temp, "bin\\agent.cmd")
        );
        // No PATHEXT means Go's default list; a list without dots still works.
        assert_eq!(
            resolve_with("agent", &env(&bin, ""), &temp.0),
            found(&temp, "bin\\agent.cmd")
        );
        assert_eq!(
            resolve_with("agent", &env(&bin, "EXE;cmd"), &temp.0),
            found(&temp, "bin\\agent.cmd")
        );
    }

    #[test]
    fn a_name_with_an_extension_is_tried_as_it_is_first() {
        let temp = TempDir::new("ext");
        temp.file("bin\\agent.cmd", "");
        temp.file("bin\\tool.bat.exe", "");
        let path = env(&temp.path("bin"), EXTS);
        assert_eq!(
            resolve_with("agent.cmd", &path, &temp.0),
            found(&temp, "bin\\agent.cmd")
        );
        // Go keeps trying the extensions, so "tool.bat.exe" is found as "tool.bat".
        assert_eq!(
            resolve_with("tool.bat", &path, &temp.0),
            found(&temp, "bin\\tool.bat.exe")
        );
    }

    #[test]
    fn folders_are_never_programs() {
        let temp = TempDir::new("folder");
        std::fs::create_dir_all(temp.0.join("bin").join("agent.cmd")).unwrap();
        assert_eq!(
            resolve_with("agent", &env(&temp.path("bin"), EXTS), &temp.0),
            None
        );
    }

    /// Go: `ErrDot`. The current folder is usually the project.
    #[test]
    fn a_program_only_in_the_current_folder_is_never_found() {
        let temp = TempDir::new("dot");
        temp.file("project\\agent.cmd", "");
        temp.file("bin\\other.cmd", "");
        let project = temp.0.join("project");
        assert_eq!(
            resolve_with("agent", &env(&temp.path("bin"), EXTS), &project),
            None
        );
        // A relative PATH entry is the same as the current folder.
        assert_eq!(resolve_with("agent", &env(".", EXTS), &project), None);
    }

    /// Go refuses the program when the current folder's copy is a different file, and
    /// accepts it when the current folder is itself on PATH.
    #[test]
    fn a_program_in_both_places_must_be_the_same_file() {
        let temp = TempDir::new("both");
        temp.file("project\\agent.cmd", "project copy");
        temp.file("bin\\agent.cmd", "real");
        let (project, bin) = (temp.0.join("project"), temp.0.join("bin"));
        let path = env(&temp.path("bin"), EXTS);
        assert_eq!(resolve_with("agent", &path, &project), None);
        assert_eq!(
            resolve_with("agent", &path, &bin),
            found(&temp, "bin\\agent.cmd")
        );
        // With NoDefaultCurrentDirectoryInExePath the current folder isn't looked at.
        let skip = Env {
            skip_current_folder: true,
            ..path
        };
        assert_eq!(
            resolve_with("agent", &skip, &project),
            found(&temp, "bin\\agent.cmd")
        );
    }

    #[test]
    fn a_path_with_a_folder_is_checked_as_given() {
        let temp = TempDir::new("given");
        temp.file("bin\\agent.cmd", "");
        let given = temp.path("bin\\agent");
        assert_eq!(
            resolve_with(&given, &env("", EXTS), &temp.0),
            found(&temp, "bin\\agent.cmd")
        );
        // Go returns a relative one as it is, too.
        assert_eq!(
            resolve_with("bin/agent", &env("", EXTS), &temp.0),
            Some(PathBuf::from("bin/agent.cmd"))
        );
    }

    #[test]
    fn same_file_tells_files_apart() {
        let temp = TempDir::new("same");
        let a = temp.file("a.txt", "x");
        let b = temp.file("b.txt", "x");
        assert!(same_file(&a, &a));
        assert!(!same_file(&a, &b));
        assert!(!same_file(&a, &temp.0.join("missing")));
    }
}
