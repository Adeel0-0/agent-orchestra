//! How a project folder is named, copied from Go's `resolveStrict` and `normcase`
//! (`internal/app/platform_{windows,unix}.go`) and the name rule in `AddProject`.

use std::fs;
use std::io;

use orchestra_platform::gopath::{self, Style};

use crate::core::config::go_abs;

/// Go's `resolveStrict` (Python's `Path(p).resolve(strict=True)`): the absolute path of
/// an existing item with its links resolved.
///
/// On Windows the system names the final path (`GetFinalPathNameByHandleW`, which
/// `std::fs::canonicalize` calls the way Go does) and the `\\?\` prefix is taken off as
/// Go does. Go falls back to `filepath.EvalSymlinks` when that call fails but the item
/// exists; Rust reports the item as missing instead (see `docs/rust/PORTING.md`).
///
/// Elsewhere it is Go's `filepath.EvalSymlinks` of the absolute path, link by link.
///
/// A result that isn't valid Unicode is an error (review L4).
pub(crate) fn resolve_strict(p: &str) -> io::Result<String> {
    #[cfg(test)]
    slow_resolve::wait(p);
    let abs = go_abs(p).map_err(|err| io::Error::other(err.to_string()))?;
    #[cfg(windows)]
    {
        match fs::canonicalize(&abs) {
            Ok(final_path) => match final_path.into_os_string().into_string() {
                Ok(text) => Ok(strip_extended_prefix(&text)),
                Err(_) => Err(not_unicode()),
            },
            Err(err) => {
                fs::metadata(&abs)?;
                Err(err)
            }
        }
    }
    #[cfg(not(windows))]
    {
        walk_symlinks(&abs)
    }
}

/// A resolved path that isn't valid Unicode. Go keeps its bytes; Rust refuses it, since
/// replacing the bad parts could name a different folder (see `docs/rust/PORTING.md`).
fn not_unicode() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "path is not valid Unicode")
}

/// Go's `stripExtendedPrefix`: `\\?\D:\x` becomes `D:\x` and `\\?\UNC\srv\share`
/// becomes `\\srv\share`; anything else is kept.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn strip_extended_prefix(p: &str) -> String {
    if let Some(rest) = p.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if p.starts_with(r"\\?\") && p.as_bytes().get(5) == Some(&b':') {
        return p[4..].to_owned();
    }
    p.to_owned()
}

/// Go's `filepath.EvalSymlinks` on Linux and macOS (`walkSymlinks`), for an absolute,
/// clean path. The result is cleaned.
#[cfg(not(windows))]
fn walk_symlinks(path: &str) -> io::Result<String> {
    use std::os::unix::ffi::OsStrExt as _;

    /// Go: "EvalSymlinks: too many links".
    const MAX_LINKS: usize = 255;
    let mut path: Vec<u8> = path.as_bytes().to_vec();
    let mut vol_len = usize::from(path.first() == Some(&b'/'));
    let mut vol: Vec<u8> = path[..vol_len].to_vec();
    let mut dest = vol.clone();
    let mut links = 0;
    let mut end = vol_len;
    while end < path.len() {
        let mut start = end;
        while start < path.len() && path[start] == b'/' {
            start += 1;
        }
        end = start;
        while end < path.len() && path[end] != b'/' {
            end += 1;
        }
        let part = &path[start..end];
        if part.is_empty() {
            break;
        }
        if part == b"." {
            continue;
        }
        if part == b".." {
            let slash = dest[vol_len.min(dest.len())..]
                .iter()
                .rposition(|&c| c == b'/')
                .map(|i| i + vol_len);
            match slash {
                Some(r) if &dest[r + 1..] != b".." => dest.truncate(r),
                _ => {
                    if dest.len() > vol_len {
                        dest.push(b'/');
                    }
                    dest.extend_from_slice(b"..");
                }
            }
            continue;
        }
        if !dest.is_empty() && dest.last() != Some(&b'/') {
            dest.push(b'/');
        }
        dest.extend_from_slice(part);
        let name = std::ffi::OsStr::from_bytes(&dest);
        let info = fs::symlink_metadata(name)?;
        if !info.file_type().is_symlink() {
            if !info.is_dir() && end < path.len() {
                // Go: syscall.ENOTDIR.
                return Err(io::Error::from_raw_os_error(20));
            }
            continue;
        }
        links += 1;
        if links > MAX_LINKS {
            return Err(io::Error::other("EvalSymlinks: too many links"));
        }
        let link = fs::read_link(name)?;
        let link = link.as_os_str().as_bytes().to_vec();
        let mut rest = link.clone();
        rest.extend_from_slice(&path[end..]);
        path = rest;
        if link.first() == Some(&b'/') {
            dest = vec![b'/'];
            end = 1;
            vol = vec![b'/'];
            vol_len = 1;
        } else {
            let slash = dest[vol_len.min(dest.len())..]
                .iter()
                .rposition(|&c| c == b'/')
                .map(|i| i + vol_len);
            match slash {
                Some(r) => dest.truncate(r),
                None => dest.clone_from(&vol),
            }
            end = 0;
        }
    }
    let text = String::from_utf8(dest).map_err(|_| not_unicode())?;
    Ok(gopath::clean(Style::Unix, &text))
}

/// Go's `normcase` (Python's `os.path.normcase`): on Windows `/` becomes `\` and the
/// text is lowercased with Go's `strings.ToLower`; elsewhere it is unchanged.
pub(crate) fn normcase(p: &str) -> String {
    if cfg!(windows) {
        crate::watcher::fnmatch::go_lower(&p.replace('/', "\\"))
    } else {
        p.to_owned()
    }
}

/// The name `AddProject` gives a folder: its last part, or the whole path for a drive
/// or file-system root, which has no name.
pub(crate) fn project_name(folder: &str) -> String {
    let style = Style::NATIVE;
    let name = gopath::base(style, folder);
    let sep = if cfg!(windows) { "\\" } else { "/" };
    if name.is_empty() || name == "." || name == sep || folder.ends_with(sep) {
        return folder.to_owned();
    }
    name
}

/// A test hook: paths whose resolving is made slow, as an unreachable network share
/// or a hung mount would be.
#[cfg(test)]
pub(crate) mod slow_resolve {
    use std::sync::{Mutex, PoisonError};
    use std::time::Duration;

    static PATHS: Mutex<Vec<(String, Duration)>> = Mutex::new(Vec::new());

    /// Makes resolving exactly `path` take `delay`.
    pub(crate) fn add(path: &str, delay: Duration) {
        PATHS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((path.to_owned(), delay));
    }

    pub(super) fn wait(path: &str) {
        let delay = PATHS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, d)| *d);
        if let Some(delay) = delay {
            std::thread::sleep(delay);
        }
    }
}
