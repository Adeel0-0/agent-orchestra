//! The bounded text tools, confined to the project (Go: `internal/tools/fs.go`).

use std::fs;

use orchestra_platform::gopath::{self, Style};

use super::goos::{self, go_text};
use super::paths::{
    is_device_path, is_protected_part, is_reserved_part, is_within, join_lexical, lexical_parts,
    relative_to, to_posix,
};
use super::realpath::{link_count, link_kind, realpath};
use super::text::{fnmatch_case, split_lines};
use super::{
    Args, DEFAULT_SCAN_LIMIT, FILE_LIMIT, OUTPUT_LIMIT, ToolError, ToolResult, bounded, int_arg,
    string_arg,
};

const NATIVE: Style = Style::NATIVE;
const WINDOWS: bool = cfg!(windows);

/// Folders that glob and grep never search (Go: `excludedDirs`).
const EXCLUDED_DIRS: [&str; 5] = [".git", ".orchestra", "node_modules", ".venv", "__pycache__"];

/// The tools [`FileTools::execute`] runs (Go: `fileToolNames`).
const FILE_TOOL_NAMES: [&str; 6] = [
    "read_file",
    "list_dir",
    "glob",
    "grep",
    "write_file",
    "edit_file",
];

/// The most entries `list_dir` shows.
const LIST_LIMIT: usize = 1000;

/// The longest path argument, in bytes (owner, 2026-12-11; Go has no cap). Windows paths
/// can't be longer, and deep paths otherwise cost unbounded work in `mkdir_all`.
pub(super) const PATH_LIMIT: usize = 32 * 1024;

/// The longest glob pattern, in bytes (owner, 2026-12-11; Go has no cap). A pattern's
/// match costs time in proportion to its length times the path's depth.
pub(super) const GLOB_PATTERN_LIMIT: usize = 4 * 1024;

/// The bounded text tools, confined to `root` (Go: `FileTools`).
#[derive(Clone, Debug)]
pub struct FileTools {
    /// The resolved project folder.
    pub root: String,
    /// How many files glob and grep visit at most.
    pub scan_limit: usize,
}

/// How a file walk ended early.
enum WalkEnd {
    /// The visitor asked to stop.
    Stopped,
    /// More than `scan_limit` files were seen (Go: `errScanLimit`).
    ScanLimit,
}

impl FileTools {
    /// Resolves `root`, which must be an existing folder. A `scan_limit` of 0 means
    /// [`DEFAULT_SCAN_LIMIT`] (Go: `NewFileTools`).
    ///
    /// # Errors
    ///
    /// Go's error text if `root` is missing or isn't a folder.
    pub fn new(root: &str, scan_limit: usize) -> Result<Self, ToolError> {
        let resolved = resolve_strict(root)?;
        let meta =
            fs::metadata(&resolved).map_err(|err| goos::path_error(STAT_OP, &resolved, &err))?;
        if !meta.is_dir() {
            return Err(ToolError::new("Project root must be a directory"));
        }
        Ok(Self {
            root: resolved,
            scan_limit: if scan_limit == 0 {
                DEFAULT_SCAN_LIMIT
            } else {
                scan_limit
            },
        })
    }

    /// Confines a model-supplied path to the project and returns the resolved absolute
    /// path (Go: `Resolve`). `write` also refuses `.git` and `.orchestra` metadata
    /// (lexically and resolved, so junction and symlink aliases count) and hard-linked
    /// files. Concurrent filesystem changes by another process are not guarded against.
    ///
    /// # Errors
    ///
    /// Go's message for each refusal, checked in Go's order.
    pub fn resolve(&self, path: &str, write: bool) -> Result<String, ToolError> {
        if path.is_empty() || path.contains('\0') {
            return Err(ToolError::new("path must be a non-empty string"));
        }
        if path.len() > PATH_LIMIT {
            return Err(ToolError::new("Path exceeds 32 KiB limit"));
        }
        if WINDOWS && is_device_path(path) {
            return Err(ToolError::new(
                "Device paths and alternate streams are not supported",
            ));
        }
        let joined = join_lexical(&self.root, path);
        // Refuse lexical escapes before touching the filesystem: an absolute or UNC path
        // elsewhere is never opened (no network access for \\host paths).
        let cleaned = gopath::clean(NATIVE, &joined);
        if !is_within(&self.root, &cleaned) {
            return Err(ToolError::new("Path leaves the project root"));
        }
        if WINDOWS && lexical_parts(&cleaned).iter().any(|p| is_reserved_part(p)) {
            return Err(ToolError::new("Reserved Windows path"));
        }
        let target = realpath(&joined)?;
        if !is_within(&self.root, &target) {
            return Err(ToolError::new("Path leaves the project root"));
        }
        if WINDOWS {
            if relative_to(&self.root, &target).contains(':') {
                return Err(ToolError::new(
                    "Device paths and alternate streams are not supported",
                ));
            }
            if lexical_parts(&target).iter().any(|p| is_reserved_part(p)) {
                return Err(ToolError::new("Reserved Windows path"));
            }
        }
        if write {
            for candidate in [&joined, &target] {
                if lexical_parts(candidate)
                    .iter()
                    .any(|p| is_protected_part(p))
                {
                    return Err(ToolError::new(
                        "Writes to .git and .orchestra metadata are forbidden",
                    ));
                }
            }
            if fs::metadata(&target).is_ok_and(|m| m.is_file())
                && link_count(&target).is_ok_and(|n| n > 1)
            {
                return Err(ToolError::new(
                    "Writes to hardlinked files are forbidden; the target may alias protected metadata",
                ));
            }
        }
        Ok(target)
    }

    /// A UTF-8 text file of at most [`FILE_LIMIT`] bytes (Go: `Read`).
    ///
    /// # Errors
    ///
    /// Go's error text when it can't be read or isn't such a file.
    pub fn read(&self, path: &str) -> Result<String, ToolError> {
        let file = goos::open(path)?;
        let raw = goos::read_limited(file, path, FILE_LIMIT as u64 + 1)?;
        if raw.len() > FILE_LIMIT {
            return Err(ToolError::new("File exceeds 1 MiB text-tool limit"));
        }
        if raw.contains(&0) {
            return Err(ToolError::new("Binary files are not supported"));
        }
        String::from_utf8(raw)
            .map_err(|_| ToolError::new("'utf-8' codec can't decode the file: invalid UTF-8"))
    }

    /// Runs one file tool (Go: `Execute`). Errors are tool failures for the model.
    ///
    /// # Errors
    ///
    /// Go's error text for an unknown tool, bad arguments, a refused path or a failed
    /// file operation.
    pub fn execute(&self, name: &str, args: &Args) -> Result<ToolResult, ToolError> {
        if !FILE_TOOL_NAMES.contains(&name) {
            return Err(ToolError::new(format!("Unknown tool: {name}")));
        }
        let raw = string_arg(args, "path", Some("."))?;
        let path = self.resolve(&raw, name == "write_file" || name == "edit_file")?;
        match name {
            "read_file" => self.read_file(&path, args),
            "list_dir" => Self::list_dir(&path),
            "glob" | "grep" => self.search(name, &path, args),
            _ => self.write(name, &path, args),
        }
    }

    fn read_file(&self, path: &str, args: &Args) -> Result<ToolResult, ToolError> {
        let text = self.read(path)?;
        let offset = args.get("offset");
        let limit = args.get("limit");
        let bad = || {
            ToolError::new(
                "offset must be a non-negative line index; limit must be 1 to 2000 lines",
            )
        };
        let offset = match offset.map(int_arg) {
            None => 0,
            Some(Some(n)) if n >= 0 => n,
            Some(_) => return Err(bad()),
        };
        let limit = match limit.map(int_arg) {
            None => 200,
            Some(Some(n)) if (1..=2000).contains(&n) => n,
            Some(_) => return Err(bad()),
        };
        let has_range = args.contains_key("offset") || args.contains_key("limit");
        let lines = split_lines(&text, true);
        let count = lines.len();
        // Offsets past the end saturate, as they can't select anything.
        let offset = usize::try_from(offset).unwrap_or(usize::MAX);
        let limit = usize::try_from(limit).unwrap_or(2000);
        let mut end = offset.min(count);
        let mut selected: Vec<&str> = Vec::new();
        let mut size = 0;
        if offset < count {
            for line in &lines[offset..count.min(offset.saturating_add(limit))] {
                let n = line.chars().count();
                if size + n > OUTPUT_LIMIT - 200 {
                    if selected.is_empty() {
                        return Ok(ok(format!(
                            "{}\n[line {} exceeds output cap; use an approved command to inspect the long line]",
                            bounded(line, OUTPUT_LIMIT - 200),
                            offset + 1
                        )));
                    }
                    break;
                }
                selected.push(line);
                size += n;
                end += 1;
            }
        }
        if !has_range && end == count {
            return Ok(ok(text));
        }
        let first = if selected.is_empty() { end } else { offset + 1 };
        let footer = format!(
            "\n[lines {first}-{end} of {count}; {} lines remain; next offset: {end}]",
            count - end
        );
        Ok(ok(selected.concat() + &footer))
    }

    fn list_dir(path: &str) -> Result<ToolResult, ToolError> {
        let entries = read_dir_go(path)?;
        let mut names: Vec<String> = Vec::new();
        for entry in entries {
            if names.len() >= LIST_LIMIT {
                names.push("[listing truncated]".to_owned());
                break;
            }
            let mut name = entry.name;
            if entry.dir_no_follow {
                name.push('/');
            }
            names.push(name);
        }
        names.sort();
        Ok(ok(bounded(&names.join("\n"), OUTPUT_LIMIT)))
    }

    fn search(&self, name: &str, path: &str, args: &Args) -> Result<ToolResult, ToolError> {
        let pattern = string_arg(args, "pattern", None)?;
        let mut pattern_parts = lexical_parts(&pattern);
        if name == "glob" {
            if pattern.len() > GLOB_PATTERN_LIMIT {
                return Err(ToolError::new("Glob pattern exceeds 4 KiB limit"));
            }
            if gopath::is_abs(NATIVE, &pattern) || pattern_parts.iter().any(|p| p == "..") {
                return Err(ToolError::new("glob pattern must stay inside the project"));
            }
            let vol = gopath::volume_name(NATIVE, &pattern);
            if !vol.is_empty() {
                pattern_parts.insert(0, vol);
            }
        }
        let mut lines: Vec<String> = Vec::new();
        let mut size = 0;
        let mut done = false;
        let mut visit = |p: &str| -> bool {
            let rel = to_posix(&relative_to(&self.root, p));
            let mut matches: Vec<String> = Vec::new();
            if name == "glob" {
                if glob_matches(&lexical_parts(&relative_to(path, p)), &pattern_parts) {
                    matches.push(rel);
                }
            } else {
                let Ok(text) = self.read(p) else {
                    return true;
                };
                for (i, line) in split_lines(&text, false).iter().enumerate() {
                    if line.contains(pattern.as_str()) {
                        matches.push(format!("{rel}:{}:{line}", i + 1));
                    }
                }
            }
            for m in matches {
                size += m.chars().count() + 1;
                lines.push(m);
                if size > OUTPUT_LIMIT {
                    done = true;
                    return false;
                }
            }
            true
        };
        if fs::metadata(path).is_ok_and(|m| m.is_file()) {
            visit(path);
        } else if let Err(WalkEnd::ScanLimit) = self.walk_files(path, &mut visit)
            && !done
        {
            lines.push(format!(
                "[scan truncated after {} files; narrow the search path]",
                self.scan_limit
            ));
        }
        Ok(ok(bounded(&lines.join("\n"), OUTPUT_LIMIT)))
    }

    /// Visits files below `start` like `os.walk(followlinks=False)`: each folder's files
    /// (sorted) before its subfolders (sorted), depth first. Links, junctions (on
    /// Windows any reparse point), generated folders and anything resolving outside the
    /// project are skipped, and so are folders that can't be read (Go: `walkFiles`). The
    /// folders still to visit are kept on an explicit stack, so a deep tree can't
    /// overflow the thread's stack.
    fn walk_files(&self, start: &str, visit: &mut dyn FnMut(&str) -> bool) -> Result<(), WalkEnd> {
        let mut scanned = 0usize;
        let first = self.walk_dir(start, visit, &mut scanned)?;
        let mut pending: Vec<std::vec::IntoIter<String>> = vec![first.into_iter()];
        while let Some(siblings) = pending.last_mut() {
            let Some(dir) = siblings.next() else {
                pending.pop();
                continue;
            };
            let subdirs = self.walk_dir(&dir, visit, &mut scanned)?;
            pending.push(subdirs.into_iter());
        }
        Ok(())
    }

    /// Visits the files of `dir` and returns the subfolders to walk next, in order.
    fn walk_dir(
        &self,
        dir: &str,
        visit: &mut dyn FnMut(&str) -> bool,
        scanned: &mut usize,
    ) -> Result<Vec<String>, WalkEnd> {
        let Ok(entries) = read_dir_sorted(dir) else {
            return Ok(Vec::new());
        };
        let mut dirs: Vec<String> = Vec::new();
        let mut files: Vec<(String, bool)> = Vec::new();
        for entry in entries {
            if entry.is_dir_following {
                // Windows: a reparse point in the listing is never entered, whatever its
                // tag (a PORTING.md row; Go asks for the tag by name).
                if !(WINDOWS && entry.link_like) {
                    dirs.push(entry.name);
                }
            } else {
                files.push((entry.name, WINDOWS && entry.link_like));
            }
        }
        for (name, reparse_point) in files {
            *scanned += 1;
            if *scanned > self.scan_limit {
                return Err(WalkEnd::ScanLimit);
            }
            let p = gopath::join(NATIVE, dir, &name);
            if reparse_point || link_kind(&p).0 {
                continue;
            }
            if !realpath(&p).is_ok_and(|r| is_within(&self.root, &r)) {
                continue;
            }
            if !visit(&p) {
                return Err(WalkEnd::Stopped);
            }
        }
        let mut subdirs = Vec::new();
        for name in dirs {
            if EXCLUDED_DIRS.contains(&name.as_str()) {
                continue;
            }
            let p = gopath::join(NATIVE, dir, &name);
            let (symlink, junction) = link_kind(&p);
            if symlink || junction {
                continue;
            }
            if !realpath(&p).is_ok_and(|r| is_within(&self.root, &r)) {
                continue;
            }
            subdirs.push(p);
        }
        Ok(subdirs)
    }

    fn write(&self, name: &str, path: &str, args: &Args) -> Result<ToolResult, ToolError> {
        let existed = fs::metadata(path).is_ok();
        let text = if name == "write_file" {
            string_arg(args, "content", None)?
        } else {
            let old = string_arg(args, "old", None)?;
            let replacement = string_arg(args, "new", None)?;
            let current = self.read(path)?;
            if old.is_empty() || current.matches(old.as_str()).count() != 1 {
                return Err(ToolError::new(
                    "edit_file requires exactly one non-empty match; file unchanged",
                ));
            }
            current.replacen(old.as_str(), &replacement, 1)
        };
        if text.len() > FILE_LIMIT {
            return Err(ToolError::new("Write exceeds 1 MiB text-tool limit"));
        }
        goos::mkdir_all(&gopath::dir(NATIVE, path))?;
        goos::write_file(path, text.as_bytes())?;
        Ok(ToolResult {
            output: "File written.".to_owned(),
            ok: true,
            path: to_posix(&relative_to(&self.root, path)),
            kind: if existed { "update" } else { "add" }.to_owned(),
        })
    }
}

fn ok(output: String) -> ToolResult {
    ToolResult {
        output,
        ok: true,
        ..ToolResult::default()
    }
}

/// Go's `resolveStrict` in this package: the absolute path, which must exist, with its
/// links resolved by [`realpath`].
fn resolve_strict(p: &str) -> Result<String, ToolError> {
    let abs = crate::core::config::go_abs(p).map_err(|err| ToolError::new(err.to_string()))?;
    fs::metadata(&abs).map_err(|err| goos::path_error(STAT_OP, &abs, &err))?;
    realpath(&abs)
}

/// The operation Go's `os.Stat` names when it fails.
const STAT_OP: &str = if WINDOWS {
    "GetFileAttributesEx"
} else {
    "stat"
};

/// One folder entry, as the walk and the listing need it.
struct Entry {
    name: String,
    /// `DirEntry.is_dir()` with links followed (Go: `entryIsDir`).
    is_dir_following: bool,
    /// `DirEntry.is_dir(follow_symlinks=False)`: a junction counts as a folder, a
    /// folder symlink does not (Go: `dirNoFollow`).
    dir_no_follow: bool,
    /// [`is_link_like`]: a symlink, or on Windows any reparse point, from the listing.
    link_like: bool,
}

/// Go's `os.Open(path)` then `ReadDir(-1)`: the entries in the system's order, with
/// Go's errors.
fn read_dir_go(path: &str) -> Result<Vec<Entry>, ToolError> {
    drop(goos::open(path)?);
    let iter = fs::read_dir(path).map_err(|err| readdir_error(path, &err))?;
    let mut entries = Vec::new();
    for item in iter {
        let item = item.map_err(|err| readdir_error(path, &err))?;
        entries.push(entry(path, &item));
    }
    Ok(entries)
}

/// Go's error for listing something that opened but isn't a folder. Go reads the open
/// handle; Rust asks again by name, so the reason is Go's for a file.
fn readdir_error(path: &str, err: &std::io::Error) -> ToolError {
    let is_dir = fs::metadata(path).is_ok_and(|m| m.is_dir());
    if is_dir {
        return goos::path_error(READDIR_OP, path, err);
    }
    let reason = std::io::Error::from_raw_os_error(if WINDOWS { 3 } else { 20 });
    ToolError::new(format!("{READDIR_OP} {path}: {}", go_text(&reason)))
}

/// The operation Go names when reading a folder fails.
const READDIR_OP: &str = if cfg!(windows) {
    "readdir"
} else if cfg!(target_os = "macos") {
    "fdopendir"
} else {
    "readdirent"
};

/// Go's `os.ReadDir`: entries sorted by name; `Err` when the folder can't be read.
fn read_dir_sorted(dir: &str) -> std::io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in fs::read_dir(dir)? {
        entries.push(entry(dir, &item?));
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

fn entry(dir: &str, item: &fs::DirEntry) -> Entry {
    let name = item.file_name().to_string_lossy().into_owned();
    let p = gopath::join(NATIVE, dir, &name);
    let file_type = item.file_type().ok();
    let plain_dir = file_type.is_some_and(|t| t.is_dir());
    let link = is_link_like(item);
    Entry {
        is_dir_following: if link {
            fs::metadata(&p).is_ok_and(|m| m.is_dir())
        } else {
            plain_dir
        },
        dir_no_follow: plain_dir || (WINDOWS && link && link_kind(&p).1),
        link_like: link,
        name,
    }
}

/// Whether Go's `DirEntry.Type()` has `ModeSymlink` or `ModeIrregular`: a symlink, or
/// on Windows any reparse point.
fn is_link_like(item: &fs::DirEntry) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        /// `FILE_ATTRIBUTE_REPARSE_POINT`.
        const REPARSE_POINT: u32 = 0x400;
        item.metadata()
            .is_ok_and(|m| m.file_attributes() & REPARSE_POINT != 0)
    }
    #[cfg(not(windows))]
    {
        item.file_type().is_ok_and(|t| t.is_symlink())
    }
}

/// An anchored path glob: `*` stays in one segment and `**` spans zero or more segments
/// (Go: `globMatches`). Go recurses with a memo; this walks the patterns in order and
/// keeps the set of path positions reachable so far, which gives the same answer in
/// bounded stack. Segment matches are only tried from reachable positions.
fn glob_matches(parts: &[String], patterns: &[String]) -> bool {
    // reachable[i]: the patterns so far can match exactly parts[..i].
    let mut reachable = vec![false; parts.len() + 1];
    reachable[0] = true;
    for pattern in patterns {
        if pattern == "**" {
            // Zero or more segments: everything from the first reachable position on.
            let Some(first) = reachable.iter().position(|&r| r) else {
                return false;
            };
            reachable[first..].fill(true);
            continue;
        }
        let mut next = vec![false; parts.len() + 1];
        let mut any = false;
        for (i, part) in parts.iter().enumerate() {
            if reachable[i] && fnmatch_case(part, pattern) {
                next[i + 1] = true;
                any = true;
            }
        }
        if !any {
            return false;
        }
        reachable = next;
    }
    reachable[parts.len()]
}

#[cfg(test)]
#[path = "fs_tests.rs"]
mod tests;
