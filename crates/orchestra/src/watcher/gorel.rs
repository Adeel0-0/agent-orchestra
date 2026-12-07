//! Go's `filepath.Rel` (Go 1.27.2), for the watcher's relative paths.

use orchestra_platform::gopath::{self, Style};

/// Go's `filepath.Rel(base, targ)` with the rules of this system. `None` is Go's error
/// ("can't make … relative to …").
pub fn rel(base: &str, targ: &str) -> Option<String> {
    rel_in(Style::NATIVE, base, targ)
}

/// Go's `filepath.Rel` with the given rules. Windows compares names with Go's
/// `strings.EqualFold`.
pub fn rel_in(style: Style, basepath: &str, targpath: &str) -> Option<String> {
    let (sep, same): (char, fn(&str, &str) -> bool) = match style {
        Style::Windows => ('\\', equal_fold),
        Style::Unix => ('/', |a, b| a == b),
    };
    let base_vol = gopath::volume_name(style, basepath);
    let targ_vol = gopath::volume_name(style, targpath);
    let base_clean = gopath::clean(style, basepath);
    let targ_clean = gopath::clean(style, targpath);
    if same(&targ_clean, &base_clean) {
        return Some(".".to_owned());
    }
    let mut base = base_clean.get(base_vol.len()..).unwrap_or_default();
    let targ = targ_clean.get(targ_vol.len()..).unwrap_or_default();
    if base == "." {
        base = "";
    } else if base.is_empty() && base_vol.len() > 2 {
        // UNC root: treat it as rooted.
        base = if sep == '\\' { "\\" } else { "/" };
    }
    let base_slashed = base.starts_with(sep);
    let targ_slashed = targ.starts_with(sep);
    if base_slashed != targ_slashed || !same(&base_vol, &targ_vol) {
        return None;
    }
    let (b, t) = (base.as_bytes(), targ.as_bytes());
    let sep_byte = if sep == '\\' { b'\\' } else { b'/' };
    let (bl, tl) = (b.len(), t.len());
    let (mut b0, mut bi, mut t0, mut ti) = (0, 0, 0, 0);
    loop {
        while bi < bl && b[bi] != sep_byte {
            bi += 1;
        }
        while ti < tl && t[ti] != sep_byte {
            ti += 1;
        }
        if !same(targ.get(t0..ti)?, base.get(b0..bi)?) {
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
        if b0 >= bl && t0 >= tl {
            break;
        }
    }
    if base.get(b0..bi)? == ".." {
        return None;
    }
    if b0 != bl {
        // Base elements left: go up before going down.
        let seps = base.get(b0..bl)?.matches(sep).count();
        let mut out = String::from("..");
        for _ in 0..seps {
            out.push(sep);
            out.push_str("..");
        }
        if t0 != tl {
            out.push(sep);
            out.push_str(targ.get(t0..)?);
        }
        return Some(out);
    }
    Some(targ.get(t0..)?.to_owned())
}

/// Go's `strings.EqualFold`: equal under simple case folding. Rust has no folding
/// table, so two characters count as equal when they are equal, or have the same
/// single-character lowercase or uppercase form.
fn equal_fold(a: &str, b: &str) -> bool {
    let mut a = a.chars();
    let mut b = b.chars();
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if fold_eq(x, y) => {}
            _ => return false,
        }
    }
}

fn fold_eq(x: char, y: char) -> bool {
    fn single(mut it: impl Iterator<Item = char>) -> Option<char> {
        match (it.next(), it.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        }
    }
    x == y
        || single(x.to_lowercase()).is_some_and(|l| Some(l) == single(y.to_lowercase()))
        || single(x.to_uppercase()).is_some_and(|u| Some(u) == single(y.to_uppercase()))
}
