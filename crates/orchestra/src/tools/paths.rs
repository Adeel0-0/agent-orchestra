//! Path text rules of the file tools (Go: `internal/tools/pathutil.go`), plus Go's
//! `filepath.Rel`. Like Go, they follow the rules of the system the program runs on.

use orchestra_platform::gopath::{self, Style};

use crate::core::config::go_abs;
use crate::store::fold_key;

const NATIVE: Style = Style::NATIVE;
const WINDOWS: bool = cfg!(windows);

/// Go's `filepath.Separator` as text.
pub(super) const SEP: &str = if WINDOWS { "\\" } else { "/" };

/// A path separator: `/` everywhere, and `\` on Windows (Go: `isSep`).
pub(super) fn is_sep(c: u8) -> bool {
    c == b'/' || (WINDOWS && c == b'\\')
}

/// Go's `strings.EqualFold`: the same characters under Unicode simple case folding.
pub(super) fn equal_fold(a: &str, b: &str) -> bool {
    a.chars().count() == b.chars().count()
        && a.chars()
            .zip(b.chars())
            .all(|(x, y)| fold_key(x) == fold_key(y))
}

/// Windows compares path words without case, other systems exactly (Go: `sameWord`).
fn same_word(a: &str, b: &str) -> bool {
    if WINDOWS { equal_fold(a, b) } else { a == b }
}

/// The components of `p` after its volume and root, like pathlib's parts without the
/// anchor: empty and `.` components are dropped and `..` is kept (Go: `lexicalParts`).
pub(super) fn lexical_parts(p: &str) -> Vec<String> {
    let vol = gopath::volume_name(NATIVE, p).len();
    p[vol..]
        .split(|c: char| c.is_ascii() && is_sep(c as u8))
        .filter(|part| !part.is_empty() && *part != ".")
        .map(str::to_owned)
        .collect()
}

/// Joins `path` onto `root` the way pathlib's `root / path` does: an absolute path
/// replaces root, a rooted path without a drive keeps root's drive, and a
/// drive-relative path on another drive is made absolute on that drive. Nothing is
/// cleaned, so `..` stays visible to the metadata check (Go: `joinLexical`).
pub(super) fn join_lexical(root: &str, path: &str) -> String {
    if gopath::is_abs(NATIVE, path) {
        return path.to_owned();
    }
    if !WINDOWS {
        return format!("{root}/{path}");
    }
    let vol = gopath::volume_name(NATIVE, path);
    let root_vol = gopath::volume_name(NATIVE, root);
    if !vol.is_empty() && equal_fold(&vol, &root_vol) {
        return format!("{root}\\{}", &path[vol.len()..]);
    }
    if !vol.is_empty() {
        return go_abs(path).unwrap_or_else(|_| path.to_owned());
    }
    if path.as_bytes().first().is_some_and(|&c| is_sep(c)) {
        return format!("{root_vol}{path}");
    }
    format!("{root}\\{path}")
}

/// Whether `target` is `root` or below it. Both must be absolute and clean. Windows
/// compares without case, like pathlib (Go: `isWithin`).
pub(super) fn is_within(root: &str, target: &str) -> bool {
    if WINDOWS
        && !equal_fold(
            &gopath::volume_name(NATIVE, root),
            &gopath::volume_name(NATIVE, target),
        )
    {
        return false;
    }
    let Some(rel) = rel(root, target) else {
        return false;
    };
    !gopath::is_abs(NATIVE, &rel) && rel != ".." && !rel.starts_with(&format!("..{SEP}"))
}

/// `target` relative to `root`, or `target` itself if that fails (Go: `relativeTo`).
pub(super) fn relative_to(root: &str, target: &str) -> String {
    rel(root, target).unwrap_or_else(|| target.to_owned())
}

/// A relative path shown with forward slashes, like `as_posix()` (Go: `toPosix`).
pub(super) fn to_posix(rel: &str) -> String {
    if WINDOWS {
        rel.replace('\\', "/")
    } else {
        rel.to_owned()
    }
}

/// Go's `filepath.Rel`: `None` where Go returns an error.
pub(super) fn rel(basepath: &str, targpath: &str) -> Option<String> {
    let base_vol = gopath::volume_name(NATIVE, basepath);
    let targ_vol = gopath::volume_name(NATIVE, targpath);
    let base = gopath::clean(NATIVE, basepath);
    let targ = gopath::clean(NATIVE, targpath);
    if same_word(&targ, &base) {
        return Some(".".to_owned());
    }
    let mut base = base[base_vol.len()..].to_owned();
    let targ = &targ[targ_vol.len()..];
    if base == "." {
        base.clear();
    } else if base.is_empty() && WINDOWS && base_vol.len() > 2 {
        // Treat any target matching a `\\host\share` base as an absolute path.
        base = SEP.to_owned();
    }
    let sep = SEP.as_bytes()[0];
    let base_slashed = base.as_bytes().first() == Some(&sep);
    let targ_slashed = targ.as_bytes().first() == Some(&sep);
    if base_slashed != targ_slashed || !same_word(&base_vol, &targ_vol) {
        return None;
    }
    let (b, t) = (base.as_bytes(), targ.as_bytes());
    let (bl, tl) = (b.len(), t.len());
    let (mut b0, mut bi, mut t0, mut ti) = (0, 0, 0, 0);
    loop {
        while bi < bl && b[bi] != sep {
            bi += 1;
        }
        while ti < tl && t[ti] != sep {
            ti += 1;
        }
        if !same_word(&targ[t0..ti], &base[b0..bi]) {
            break;
        }
        if bi < bl {
            bi += 1;
        }
        if ti < tl {
            ti += 1;
        }
        b0 = bi;
        t0 = ti;
    }
    if &base[b0..bi] == ".." {
        return None;
    }
    if b0 != bl {
        // Base elements left: go up before going down.
        let seps = base[b0..bl].matches(SEP).count();
        let mut out = String::from("..");
        for _ in 0..seps {
            out.push_str(SEP);
            out.push_str("..");
        }
        if t0 != tl {
            out.push_str(SEP);
            out.push_str(&targ[t0..]);
        }
        return Some(out);
    }
    Some(targ[t0..].to_owned())
}

/// Windows device names (Python 3.12 `PureWindowsPath.is_reserved`).
fn is_reserved_name(upper: &str) -> bool {
    if matches!(upper, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") {
        return true;
    }
    ["COM", "LPT"].iter().any(|prefix| {
        upper.strip_prefix(prefix).is_some_and(|d| {
            matches!(
                d,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

/// `is_reserved` for one component: the name before the first `.` and `:` with
/// trailing spaces removed, compared without case (Go: `isReservedPart`).
pub(super) fn is_reserved_part(part: &str) -> bool {
    let name = part.split('.').next().unwrap_or_default();
    let name = name.split(':').next().unwrap_or_default();
    let name = name.trim_end_matches(' ');
    is_reserved_name(&go_upper(name))
}

/// Go's `strings.ToUpper`: each character's simple uppercase mapping.
pub(super) fn go_upper(s: &str) -> String {
    s.chars()
        .map(|c| {
            let mut upper = c.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(u), None) => u,
                _ => c,
            }
        })
        .collect()
}

/// `.git` and `.orchestra`, ignoring case and the trailing dots and spaces Windows
/// strips from names (Go: `isProtectedPart`).
pub(super) fn is_protected_part(part: &str) -> bool {
    let name = crate::watcher::fnmatch::go_lower(part.trim_end_matches([' ', '.']));
    name == ".git" || name == ".orchestra"
}

/// Win32 device and extended-length prefixes (Go: `isDevicePath`).
pub(super) fn is_device_path(p: &str) -> bool {
    let b = p.as_bytes();
    if b.len() < 3 {
        return false;
    }
    if is_sep(b[0]) && is_sep(b[1]) && (b[2] == b'?' || b[2] == b'.') {
        return true;
    }
    p.starts_with("\\??\\")
}

#[cfg(test)]
#[path = "paths_tests.rs"]
mod tests;
