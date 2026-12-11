//! Text helpers of the file tools (Go: `internal/tools/text.go`): Python's
//! `str.splitlines` and `fnmatch.fnmatchcase`.

use crate::watcher::fnmatch::Pattern;

/// The characters Python's `str.splitlines` splits on (Go: `isLineBreak`).
fn is_line_break(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r'
            | '\u{b}'
            | '\u{c}'
            | '\u{1c}'
            | '\u{1d}'
            | '\u{1e}'
            | '\u{85}'
            | '\u{2028}'
            | '\u{2029}'
    )
}

/// Python's `str.splitlines(keepends)`: `"\r\n"` is one break and a trailing break
/// doesn't start an empty line (Go: `splitLines`).
pub(super) fn split_lines(s: &str, keep_ends: bool) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if !is_line_break(c) {
            continue;
        }
        let mut end = i + c.len_utf8();
        if c == '\r' && chars.peek().is_some_and(|&(_, n)| n == '\n') {
            chars.next();
            end += 1;
        }
        lines.push(if keep_ends {
            &s[start..end]
        } else {
            &s[start..i]
        });
        start = end;
    }
    if start < s.len() {
        lines.push(&s[start..]);
    }
    lines
}

/// Python's `fnmatch.fnmatchcase` (Go: `fnmatchCase`): `*` any run, `?` one character,
/// `[seq]` and `[!seq]` sets; a backslash is an ordinary character. Like Go, the
/// pattern becomes a Go regular expression; one that doesn't compile matches only
/// itself.
pub(super) fn fnmatch_case(name: &str, pattern: &str) -> bool {
    match Pattern::compile(&translate_glob(pattern)) {
        Ok(re) => re.is_match(name),
        Err(_) => name == pattern,
    }
}

/// Go's `neverMatch` (`[^\x00-\x{10FFFF}]`), written with the characters themselves:
/// the expression reader here reads characters, not `\x` escapes, and the class is the
/// same: nothing.
const NEVER_MATCH: &str = "[^\u{0}-\u{10FFFF}]";

/// Go's `regexp.QuoteMeta` for one character.
fn quote_meta(out: &mut String, c: char) {
    if "\\.+*?()|[]{}^$".contains(c) {
        out.push('\\');
    }
    out.push(c);
}

/// Go's `translateGlob`: `fnmatch.translate` in Go's regular expression syntax.
pub(super) fn translate_glob(pattern: &str) -> String {
    let pat: Vec<char> = pattern.chars().collect();
    let n = pat.len();
    let mut out = String::from("^(?s:");
    let mut i = 0;
    while i < n {
        let c = pat[i];
        i += 1;
        match c {
            '*' => {
                while i < n && pat[i] == '*' {
                    i += 1;
                }
                out.push_str(".*");
            }
            '?' => out.push('.'),
            '[' => {
                let mut j = i;
                if j < n && pat[j] == '!' {
                    j += 1;
                }
                if j < n && pat[j] == ']' {
                    j += 1;
                }
                while j < n && pat[j] != ']' {
                    j += 1;
                }
                if j >= n {
                    out.push_str("\\[");
                    continue;
                }
                out.push_str(&glob_set(&pat, i, j));
                i = j + 1;
            }
            other => quote_meta(&mut out, other),
        }
    }
    out.push_str(")$");
    out
}

/// Go's `globSet`: translates `pat[i..j]`, the inside of a `[...]` set.
fn glob_set(pat: &[char], i: usize, j: usize) -> String {
    let inside: String = pat[i..j].iter().collect();
    let mut stuff = if inside.contains('-') {
        let mut chunks: Vec<String> = Vec::new();
        let mut i = i;
        let mut k = if pat[i] == '!' { i + 2 } else { i + 1 };
        while let Some(idx) = index_char(pat, '-', k, j) {
            chunks.push(pat[i..idx].iter().collect());
            i = idx + 1;
            k = idx + 3;
        }
        let chunk: String = pat[i..j].iter().collect();
        if chunk.is_empty() {
            if let Some(last) = chunks.last_mut() {
                last.push('-');
            }
        } else {
            chunks.push(chunk);
        }
        // Remove empty ranges, which are invalid in a regular expression.
        let mut k = chunks.len().saturating_sub(1);
        while k > 0 {
            let prev: Vec<char> = chunks[k - 1].chars().collect();
            let cur: Vec<char> = chunks[k].chars().collect();
            if let (Some(&last), Some(&first)) = (prev.last(), cur.first())
                && last > first
            {
                let merged: String = prev[..prev.len() - 1].iter().chain(&cur[1..]).collect();
                chunks[k - 1] = merged;
                chunks.remove(k);
            }
            k -= 1;
        }
        chunks
            .iter()
            .map(|s| escape_set_chunk(s, true))
            .collect::<Vec<_>>()
            .join("-")
    } else {
        escape_set_chunk(&inside, false)
    };
    if stuff.is_empty() {
        return NEVER_MATCH.to_owned();
    }
    if stuff == "!" {
        return ".".to_owned();
    }
    if let Some(rest) = stuff.strip_prefix('!') {
        stuff = format!("^{rest}");
    } else if stuff.starts_with('^') {
        stuff = format!("\\{stuff}");
    }
    format!("[{stuff}]")
}

/// Go's `escapeSetChunk`: escapes what a Go regular expression would read specially
/// inside a set.
fn escape_set_chunk(s: &str, hyphen: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '[' | ']' | '&' | '~' | '|') || (hyphen && c == '-') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Go's `indexRune`: the first `c` in `pat[from..to]`.
fn index_char(pat: &[char], c: char, from: usize, to: usize) -> Option<usize> {
    (from..to.min(pat.len())).find(|&i| pat[i] == c)
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
