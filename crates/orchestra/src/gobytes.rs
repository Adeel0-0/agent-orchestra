//! Go byte-string helpers shared by several modules.

/// Go's `bytes.TrimSpace`: drops leading and trailing Unicode white space (Go's
/// `unicode.IsSpace`, the same set as Rust's `char::is_whitespace`). Trimming stops at a
/// byte that isn't valid UTF-8.
pub(crate) fn trim_space(mut s: &[u8]) -> &[u8] {
    while let Some((c, len)) = first_char(s)
        && c.is_whitespace()
    {
        s = &s[len..];
    }
    while let Some((c, len)) = last_char(s)
        && c.is_whitespace()
    {
        s = &s[..s.len() - len];
    }
    s
}

/// The first character of `s` and its length, or `None` if `s` is empty or starts with
/// a byte that isn't valid UTF-8 (Go's `utf8.DecodeRune` gives `RuneError` then).
fn first_char(s: &[u8]) -> Option<(char, usize)> {
    let len = match *s.first()? {
        0x00..=0x7f => 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return None,
    };
    let c = std::str::from_utf8(s.get(..len)?).ok()?.chars().next()?;
    Some((c, len))
}

/// The last character of `s` and its length, as Go's `utf8.DecodeLastRune` finds it.
fn last_char(s: &[u8]) -> Option<(char, usize)> {
    let lowest = s.len().saturating_sub(4);
    let start = (lowest..s.len()).rev().find(|&i| s[i] & 0xc0 != 0x80)?;
    match first_char(&s[start..]) {
        Some((c, len)) if start + len == s.len() => Some((c, len)),
        _ => None,
    }
}
