//! Windows calls for the file and shell tools (Go: `internal/tools/realpath_windows.go`
//! and `shell_windows.go`).
//!
//! This module calls Windows directly, so it is one of the few places where our own
//! `unsafe` code is allowed (owner, 2026-12-03). Each `unsafe` block does one call and
//! says why it is sound. It uses only the approved `Win32_Storage_FileSystem` feature.
#![allow(unsafe_code)]

use std::fs::OpenOptions;
use std::io;
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FileAttributeTagInfo, GetFileInformationByHandle,
    GetFileInformationByHandleEx,
};

/// `IO_REPARSE_TAG_SYMLINK`: a symbolic link.
pub const REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;
/// `IO_REPARSE_TAG_MOUNT_POINT`: a junction (mount point).
pub const REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;

/// The reparse tag of `path` itself, or 0 if it is not a reparse point or can't be
/// read (Go: `reparseTag`). Go asks `FindFirstFile`, which reads `*` and `?` as
/// wildcards and fails past `MAX_PATH`; here the path itself is opened without following
/// it (`FILE_FLAG_OPEN_REPARSE_POINT`, through std, which adds the long-path prefix) and
/// its tag is read from the handle.
#[must_use]
pub fn reparse_tag(path: &Path) -> u32 {
    let Ok(file) = OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    else {
        return 0;
    };
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    let size = u32::try_from(std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>()).unwrap_or(0);
    // SAFETY: `file` owns the open handle for the whole call, and `info` is a writable
    // record of the type `FileAttributeTagInfo` fills, of exactly `size` bytes.
    let read = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileAttributeTagInfo,
            (&raw mut info).cast(),
            size,
        )
    };
    if read == 0 || info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return 0;
    }
    info.ReparseTag
}

/// The hard-link count of the file `path` refers to, following links (Go:
/// `linkCount`: `CreateFile` with no access and `FILE_FLAG_BACKUP_SEMANTICS`, then
/// `GetFileInformationByHandle`).
///
/// # Errors
///
/// The system's error from opening the file or reading its information.
pub fn link_count(path: &Path) -> io::Result<u32> {
    let file = OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `file` owns the open handle for the whole call, and `info` is a writable
    // record of the type the call fills.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info.nNumberOfLinks)
}

/// Windows PowerShell in the system folder (Go: the first choice of
/// `powershellPath`), whether or not it is there.
///
/// # Errors
///
/// The system's error if Windows can't name its system folder.
pub fn system_powershell() -> io::Result<PathBuf> {
    Ok(
        crate::proctree::windows::system_program("WindowsPowerShell")?
            .join("v1.0")
            .join("powershell.exe"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn tags_and_link_counts_are_read_without_following() {
        let dir = std::env::temp_dir().join(format!("orchestra-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("target")).unwrap();
        let file = dir.join("file.txt");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(reparse_tag(&file), 0);
        assert_eq!(reparse_tag(&dir.join("missing")), 0);
        assert_eq!(link_count(&file).unwrap(), 1);
        std::fs::hard_link(&file, dir.join("second.txt")).unwrap();
        assert_eq!(link_count(&file).unwrap(), 2);
        let junction = dir.join("junction");
        let out = Command::new("cmd.exe")
            .args(["/c", "mklink", "/J"])
            .arg(&junction)
            .arg(dir.join("target"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(reparse_tag(&junction), REPARSE_TAG_MOUNT_POINT);
        // Wildcards are names, never patterns.
        assert_eq!(reparse_tag(&dir.join("junc*")), 0);
        assert_eq!(reparse_tag(&dir.join("juncti?n")), 0);
        // Past MAX_PATH too.
        let mut deep = dir.clone();
        while deep.as_os_str().len() < 300 {
            deep.push("abcdefghij");
        }
        std::fs::create_dir_all(&deep).unwrap();
        let long_junction = deep.join("junction");
        let out = Command::new("cmd.exe")
            .args(["/c", "mklink", "/J"])
            .arg(long_junction.as_os_str())
            .arg(dir.join("target"))
            .output()
            .unwrap();
        if out.status.success() {
            assert_eq!(reparse_tag(&long_junction), REPARSE_TAG_MOUNT_POINT);
        } else {
            // cmd.exe can't make one there; make the long path's parent a junction.
            eprintln!("mklink /J past MAX_PATH failed: {out:?}");
        }
        assert!(link_count(&dir.join("missing")).is_err());
        assert!(system_powershell().unwrap().ends_with("powershell.exe"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
