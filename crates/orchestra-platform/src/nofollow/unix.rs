//! Linux and macOS (Go: `transcript_unix.go`). `O_NOFOLLOW` refuses a symlink at the
//! path, and `O_NONBLOCK` keeps a planted FIFO from blocking the open; then anything
//! that is not a regular file, or has more than one hard link, is refused.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use rustix::fs::OFlags;

pub(super) fn open_append_no_follow(path: &Path) -> io::Result<File> {
    let flags = (OFlags::NOFOLLOW | OFlags::NONBLOCK).bits().cast_signed();
    let file = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(flags)
        .open(path)?;
    let info = file.metadata()?;
    if !info.file_type().is_file() || info.nlink() > 1 {
        return Err(super::not_regular());
    }
    Ok(file)
}

pub(super) fn open_read_no_follow(path: &Path) -> io::Result<File> {
    let flags = (OFlags::NOFOLLOW | OFlags::NONBLOCK).bits().cast_signed();
    OpenOptions::new().read(true).custom_flags(flags).open(path)
}
