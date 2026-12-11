//! Windows (Go: `internal/tools/realpath_windows.go`).

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;

use orchestra_platform::gopath::{self, Style};
use orchestra_platform::links::{self, REPARSE_TAG_MOUNT_POINT, REPARSE_TAG_SYMLINK};

use crate::core::config::go_abs;
use crate::tools::ToolError;
use crate::tools::goos::go_text;
use crate::tools::paths::equal_fold;
use crate::watcher::fnmatch::go_lower;

const NATIVE: Style = Style::Windows;

/// Bounds nested resolution of dangling links (Go: `maxLinkDepth`).
const MAX_LINK_DEPTH: usize = 32;

/// Errors that mean "this path can't be opened as a whole; try its parent"
/// (`ntpath._getfinalpathname_nonstrict`).
const WALK_UP_ERRORS: [i32; 13] = [1, 2, 3, 5, 21, 32, 50, 67, 87, 123, 161, 1920, 1921];

/// Errors that end readlink-following without failing (`ntpath._readlink_deep`).
const READLINK_STOP_ERRORS: [i32; 12] = [1, 2, 3, 5, 21, 32, 50, 67, 87, 4390, 4392, 4393];

/// Resolves symlinks and junctions like Python's `ntpath.realpath(strict=False)` (Go:
/// `realpath`): the longest openable prefix is resolved by the system
/// (`GetFinalPathNameByHandle`, through `std::fs::canonicalize`) and the missing rest is
/// appended. A dangling link is followed by reading it, and its target is resolved
/// again, so a dangling link whose target passes through another link or junction
/// can't hide where a write would land.
pub(in crate::tools) fn realpath(p: &str) -> Result<String, ToolError> {
    realpath_depth(p, 0)
}

fn realpath_depth(p: &str, depth: usize) -> Result<String, ToolError> {
    if depth > MAX_LINK_DEPTH {
        return Err(ToolError::new("Too many levels of links"));
    }
    let abs = go_abs(p).map_err(|err| ToolError::new(err.to_string()))?;
    let mut path = gopath::clean(NATIVE, &abs);
    let mut tail = String::new();
    while !path.is_empty() {
        let err = match final_path(&path) {
            Ok(final_path) => return Ok(join_tail(&final_path, &tail)),
            Err(err) => err,
        };
        if !err
            .raw_os_error()
            .is_some_and(|code| WALK_UP_ERRORS.contains(&code))
        {
            return Err(ToolError::new(go_text(&err)));
        }
        if let Ok(target) = readlink_deep(&path)
            && !equal_fold(&target, &path)
        {
            return realpath_depth(&join_tail(&target, &tail), depth + 1);
        }
        let parent = gopath::dir(NATIVE, &path);
        if parent == path {
            return Ok(join_tail(&path, &tail));
        }
        tail = join_tail(&gopath::base(NATIVE, &path), &tail);
        path = parent;
    }
    Ok(tail)
}

fn join_tail(base: &str, tail: &str) -> String {
    if tail.is_empty() {
        base.to_owned()
    } else {
        gopath::join(NATIVE, base, tail)
    }
}

/// Opens `p` (following links) and asks Windows for its normalized path (Go:
/// `finalPath`).
fn final_path(p: &str) -> io::Result<String> {
    let resolved = fs::canonicalize(p)?;
    Ok(strip_extended_prefix(&resolved.to_string_lossy()))
}

/// Go's `stripExtendedPrefix` (this package's own: any `\\?\` is removed).
fn strip_extended_prefix(p: &str) -> String {
    if let Some(rest) = p.strip_prefix("\\\\?\\UNC\\") {
        return format!("\\\\{rest}");
    }
    p.strip_prefix("\\\\?\\").unwrap_or(p).to_owned()
}

/// Whether `err` ends readlink-following (Go: `readlinkStopErrors`). Rust reports a
/// reparse point that is neither a symlink nor a junction without an error number;
/// Go reports it as `ENOENT` (2), which stops.
fn stops_readlink(err: &io::Error) -> bool {
    err.raw_os_error()
        .is_none_or(|code| READLINK_STOP_ERRORS.contains(&code))
}

/// Follows a chain of links whose targets don't exist (Go: `readlinkDeep`).
fn readlink_deep(start: &str) -> io::Result<String> {
    let mut p = start.to_owned();
    let mut seen = HashSet::new();
    while seen.insert(go_lower(&p)) {
        let old = p.clone();
        match fs::read_link(&p) {
            Err(err) if stops_readlink(&err) => break,
            Err(err) => return Err(err),
            Ok(target) => {
                p = target.to_string_lossy().into_owned();
                if !gopath::is_abs(NATIVE, &p) {
                    let (symlink, junction) = link_kind(&old);
                    if !symlink && !junction {
                        p = old;
                        break;
                    }
                    p = gopath::join(NATIVE, &gopath::dir(NATIVE, &old), &p);
                }
            }
        }
    }
    Ok(p)
}

/// Whether `p` itself is a symlink or a junction (Go: `linkKind`).
pub(in crate::tools) fn link_kind(p: &str) -> (bool, bool) {
    match links::reparse_tag(Path::new(p)) {
        REPARSE_TAG_SYMLINK => (true, false),
        REPARSE_TAG_MOUNT_POINT => (false, true),
        _ => (false, false),
    }
}

/// The hard-link count of the file `p` refers to, following links (Go: `linkCount`).
pub(in crate::tools) fn link_count(p: &str) -> io::Result<u64> {
    links::link_count(Path::new(p)).map(u64::from)
}
