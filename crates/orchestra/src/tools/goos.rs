//! The file operations of Go's `os` package that the tools use, with Go's error texts
//! (`<op> <path>: <reason>`), because the model reads them.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};

use orchestra_platform::gopath::{self, Style};
use orchestra_platform::os_message;

use super::ToolError;
use super::paths::is_sep;

/// `FILE_FLAG_BACKUP_SEMANTICS`, which Go's `os.Open` uses so folders open too.
#[cfg(windows)]
const BACKUP_SEMANTICS: u32 = 0x0200_0000;

/// Go's text for a system error: the Windows message, or on Linux and macOS the
/// system's message with its first letter lowercased, as Go's error tables are made
/// (`mkerrors.sh`: "Bad" becomes "bad", but "STREAM" stays).
pub(crate) fn go_text(err: &io::Error) -> String {
    let text = os_message(err);
    if cfg!(windows) || err.raw_os_error().is_none() {
        return text;
    }
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(first), Some(second))
            if first.is_ascii_uppercase() && second.is_ascii_lowercase() =>
        {
            format!("{}{}", first.to_ascii_lowercase(), &text[1..])
        }
        _ => text,
    }
}

/// Go's `*PathError` text.
pub(super) fn path_error(op: &str, path: &str, err: &io::Error) -> ToolError {
    ToolError::new(format!("{op} {path}: {}", go_text(err)))
}

/// Go's `syscall.ENOTDIR`: on Windows it is `ERROR_PATH_NOT_FOUND`.
fn enotdir() -> io::Error {
    io::Error::from_raw_os_error(if cfg!(windows) { 3 } else { 20 })
}

/// Go's `os.Open`: read-only; on Windows folders open too.
pub(super) fn open(path: &str) -> Result<File, ToolError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.custom_flags(BACKUP_SEMANTICS);
    }
    options
        .open(path)
        .map_err(|err| path_error("open", path, &err))
}

/// Go's `io.ReadAll(io.LimitReader(f, limit))` on an open file, with `read <path>: ...`
/// errors.
pub(super) fn read_limited(file: File, path: &str, limit: u64) -> Result<Vec<u8>, ToolError> {
    let mut raw = Vec::new();
    file.take(limit)
        .read_to_end(&mut raw)
        .map_err(|err| path_error("read", path, &err))?;
    Ok(raw)
}

/// Go's `os.MkdirAll(path, 0o777)`, with Go's errors. Go recurses into the parent;
/// this checks the same paths in the same order (the path, then each parent up to the
/// first that exists), then makes the missing ones from the top down, so a deep path
/// can't overflow the stack.
pub(super) fn mkdir_all(path: &str) -> Result<(), ToolError> {
    let volume_len = gopath::volume_name(Style::NATIVE, path).len();
    let mut missing: Vec<&str> = Vec::new();
    let mut current = path;
    loop {
        if let Ok(meta) = fs::metadata(current) {
            if meta.is_dir() {
                break;
            }
            return Err(path_error("mkdir", current, &enotdir()));
        }
        missing.push(current);
        let parent = &current[..parent_end(current)];
        if parent.len() <= volume_len {
            break;
        }
        current = parent;
    }
    for dir in missing.into_iter().rev() {
        if let Err(err) = fs::create_dir(dir) {
            // Handle arguments like "foo/." by checking that the folder isn't there.
            if !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
                return Err(path_error("mkdir", dir, &err));
            }
        }
    }
    Ok(())
}

/// Go's `MkdirAll`: the end of the parent, before the separator in front of the last
/// element (trailing separators skipped), or 0.
fn parent_end(path: &str) -> usize {
    let b = path.as_bytes();
    let mut i = b.len();
    while i > 0 && is_sep(b[i - 1]) {
        i -= 1;
    }
    while i > 0 && !is_sep(b[i - 1]) {
        i -= 1;
    }
    i.saturating_sub(1)
}

/// Go's `os.WriteFile(path, data, 0o666)`.
pub(super) fn write_file(path: &str, data: &[u8]) -> Result<(), ToolError> {
    let mut file = match OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
    {
        Ok(file) => file,
        Err(err) => return Err(path_error("open", path, &open_write_error(path, err))),
    };
    // Go also reports a failed Close; Rust closes on drop and can't see one (a
    // PORTING.md row). Neither flushes to disk.
    file.write_all(data)
        .map_err(|err| path_error("write", path, &err))
}

/// Go's `syscall.Open` on Windows reports a folder opened for writing as `EISDIR`
/// ("is a directory") instead of "Access is denied." Linux and macOS give `EISDIR`.
fn open_write_error(path: &str, err: io::Error) -> io::Error {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        /// `FILE_ATTRIBUTE_DIRECTORY`, as `GetFileAttributes` reports it (a junction has it).
        const DIRECTORY: u32 = 0x10;
        if err.raw_os_error() == Some(5)
            && fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & DIRECTORY != 0)
        {
            return io::Error::other("is a directory");
        }
    }
    #[cfg(not(windows))]
    let _ = path;
    err
}
