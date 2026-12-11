//! Linux and macOS (Go: `internal/tools/realpath_unix.go`).

use std::collections::HashMap;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;

use orchestra_platform::gopath::{self, Style};

use crate::core::config::go_abs;
use crate::tools::ToolError;

/// Resolves symlinks like Python's `posixpath.realpath(strict=False)` (Go:
/// `realpath`): components are visited left to right, so `..` applies to the resolved
/// parent, and missing components are kept as written.
pub(in crate::tools) fn realpath(p: &str) -> Result<String, ToolError> {
    let abs = if gopath::is_abs(Style::Unix, p) {
        p.to_owned()
    } else {
        go_abs(p).map_err(|err| ToolError::new(err.to_string()))?
    };
    let mut followed = 0;
    let (out, _) = join_realpath(String::new(), &abs, &mut HashMap::new(), &mut followed)?;
    Ok(gopath::clean(Style::Unix, &out))
}

/// The most symlinks one [`realpath`] reads (owner, 2026-12-11; Go has no cap). Linux
/// allows 40 in one lookup too. It also bounds the recursion below, so a long chain of
/// links can't overflow the stack.
const MAX_FOLLOWED_LINKS: usize = 40;

/// Go: `joinRealpath`. `seen` maps a link to its resolved path, or `None` while it is
/// being resolved (a loop). `followed` counts the links read so far.
fn join_realpath(
    mut path: String,
    rest: &str,
    seen: &mut HashMap<String, Option<String>>,
    followed: &mut usize,
) -> Result<(String, bool), ToolError> {
    let mut rest = rest;
    if let Some(r) = rest.strip_prefix('/') {
        rest = r;
        path = "/".to_owned();
    }
    while !rest.is_empty() {
        let (name, after) = rest.split_once('/').unwrap_or((rest, ""));
        rest = after;
        if name.is_empty() || name == "." {
            continue;
        }
        if name == ".." {
            if path.is_empty() {
                path = "..".to_owned();
            } else {
                let (dir, base) = split_posix(&path);
                path = dir;
                if base == ".." {
                    path = join_posix(&join_posix(&path, ".."), "..");
                }
            }
            continue;
        }
        let newpath = join_posix(&path, name);
        let is_link = fs::symlink_metadata(&newpath).is_ok_and(|m| m.file_type().is_symlink());
        if !is_link {
            path = newpath;
            continue;
        }
        if let Some(resolved) = seen.get(&newpath) {
            if let Some(resolved) = resolved {
                path = resolved.clone();
                continue;
            }
            return Ok((join_posix(&newpath, rest), false)); // a symlink loop
        }
        *followed += 1;
        if *followed > MAX_FOLLOWED_LINKS {
            return Err(ToolError::new("Too many levels of symbolic links"));
        }
        seen.insert(newpath.clone(), None);
        let Ok(target) = fs::read_link(&newpath) else {
            path = newpath;
            continue;
        };
        let target = target.to_string_lossy().into_owned();
        let (joined, ok) = join_realpath(path, &target, seen, followed)?;
        path = joined;
        if !ok {
            return Ok((join_posix(&path, rest), false));
        }
        seen.insert(newpath, Some(path.clone()));
    }
    Ok((path, true))
}

/// `posixpath.split`: the head without trailing slashes, and the tail (Go:
/// `splitPosix`).
fn split_posix(p: &str) -> (String, String) {
    let i = p.rfind('/').map_or(0, |i| i + 1);
    let (head, tail) = p.split_at(i);
    let mut head = head.to_owned();
    if !head.is_empty() && !head.trim_matches('/').is_empty() {
        head = head.trim_end_matches('/').to_owned();
    }
    (head, tail.to_owned())
}

/// `posixpath.join` of two parts (Go: `joinPosix`).
fn join_posix(a: &str, b: &str) -> String {
    if b.starts_with('/') {
        b.to_owned()
    } else if a.is_empty() || a.ends_with('/') {
        format!("{a}{b}")
    } else {
        format!("{a}/{b}")
    }
}

/// Whether `p` itself is a symlink. Linux and macOS have no junctions (Go: `linkKind`).
pub(in crate::tools) fn link_kind(p: &str) -> (bool, bool) {
    (
        fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()),
        false,
    )
}

/// The hard-link count of the file `p` refers to, following links (Go: `linkCount`).
pub(in crate::tools) fn link_count(p: &str) -> io::Result<u64> {
    fs::metadata(p).map(|m| m.nlink())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::test_support::{TempDir, on_small_stack};
    use std::os::unix::fs::symlink;

    /// A link to itself resolves to the link's own path, like Python (Go: `realpath`).
    #[test]
    fn a_link_loop_resolves_to_itself() {
        let dir = TempDir::new();
        symlink("a", dir.join("a")).unwrap();
        assert_eq!(realpath(&dir.join("a")).unwrap(), dir.join("a"));
        assert_eq!(realpath(&dir.join("a/b")).unwrap(), dir.join("a/b"));
    }

    /// `..` after a link applies to the link's target, not to the folder it is in.
    #[test]
    fn dot_dot_after_a_link_uses_its_target() {
        let dir = TempDir::new();
        fs::create_dir_all(dir.join("x/y")).unwrap();
        symlink("x/y", dir.join("link")).unwrap();
        // Built by hand: `TempDir::join` cleans `link/..` away before realpath sees it.
        let raw = |rest: &str| format!("{}/{rest}", dir.0);
        assert_eq!(realpath(&raw("link/..")).unwrap(), dir.join("x"));
        assert_eq!(realpath(&raw("link/../y")).unwrap(), dir.join("x/y"));
    }

    /// Relative links are read from the folder they are in, through a chain.
    #[test]
    fn a_relative_chain_resolves() {
        let dir = TempDir::new();
        fs::create_dir_all(dir.join("d/e")).unwrap();
        fs::write(dir.join("d/e/f.txt"), "x").unwrap();
        symlink("e/f.txt", dir.join("d/one")).unwrap();
        symlink("d/one", dir.join("two")).unwrap();
        symlink("./two", dir.join("three")).unwrap();
        assert_eq!(realpath(&dir.join("three")).unwrap(), dir.join("d/e/f.txt"));
    }

    /// At most 40 links are read (owner, 2026-12-11; Go has no cap), and a long chain
    /// can't overflow the stack.
    #[test]
    fn followed_links_are_capped() {
        let dir = TempDir::new();
        fs::write(dir.join("end"), "x").unwrap();
        let mut next = "end".to_owned();
        for i in 0..MAX_FOLLOWED_LINKS {
            let name = format!("l{i}");
            symlink(&next, dir.join(&name)).unwrap();
            next = name;
        }
        assert_eq!(realpath(&dir.join(&next)).unwrap(), dir.join("end"));
        symlink(&next, dir.join("over")).unwrap();
        let over = dir.join("over");
        let err = on_small_stack(move || realpath(&over).unwrap_err().to_string());
        assert_eq!(err, "Too many levels of symbolic links");
    }
}
