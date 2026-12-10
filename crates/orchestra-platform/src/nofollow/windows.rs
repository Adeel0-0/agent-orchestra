//! Windows (Go: `transcript_windows.go`). `FILE_FLAG_OPEN_REPARSE_POINT` opens a
//! symlink or junction planted at the path itself instead of its target, and the
//! handle is then refused, as is anything that is not a plain disk file or has more
//! than one hard link. Asking for `FILE_APPEND_DATA` without `FILE_WRITE_DATA` makes
//! every write land at the end of the file.
//!
//! This module calls Windows directly, so it is one of the few places where our own
//! `unsafe` code is allowed (owner, 2026-12-03). Each `unsafe` block does one call and
//! says why it is sound.
#![allow(unsafe_code)]

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_APPEND_DATA, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_TYPE_DISK, GetFileInformationByHandle, GetFileType, SYNCHRONIZE,
};

pub(super) fn open_append_no_follow(path: &Path) -> io::Result<File> {
    // append + create is OPEN_ALWAYS, as in Go; access_mode replaces std's access.
    let file = OpenOptions::new()
        .append(true)
        .create(true)
        .access_mode(FILE_APPEND_DATA | SYNCHRONIZE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .attributes(FILE_ATTRIBUTE_NORMAL)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let handle = file.as_raw_handle();
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `handle` is the open handle `file` owns for the whole call, and `info`
    // is a writable structure of the type the call fills.
    if unsafe { GetFileInformationByHandle(handle, &raw mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `handle` is the open handle `file` owns; GetFileType only reads it.
    // As in Go, a failure (FILE_TYPE_UNKNOWN) is not a disk file and is refused.
    let kind = unsafe { GetFileType(handle) };
    let not_plain = FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY;
    if kind != FILE_TYPE_DISK || info.dwFileAttributes & not_plain != 0 || info.nNumberOfLinks > 1 {
        return Err(super::not_regular());
    }
    Ok(file)
}

pub(super) fn open_read_no_follow(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}
