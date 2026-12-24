//! Addresses and messages that are safe to store and show (Go: the second half of
//! `internal/gitsync/route.go`). Go uses regular expressions; here each pattern is matched
//! by hand and named in the function's comment. Go's `\s` is `[\t\n\f\r ]`.

use std::fmt::Write as _;

use orchestra_platform::go_quote;

use crate::sha256::sha256;

/// Characters of one address or name that are shown (Go: `maxShown`).
const MAX_SHOWN: usize = 320;
/// Addresses or names listed in a sentence (Go: `maxListed`).
pub(crate) const MAX_LISTED: usize = 20;

/// The start of a fingerprint of `s` (Go: `shortHash`).
pub(super) fn short_hash(s: &str) -> String {
    sha256(s.as_bytes())[..8]
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

fn is_space(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

/// How many bytes at the start of `b` satisfy `test`.
fn run(b: &[u8], test: impl Fn(u8) -> bool) -> usize {
    b.iter().take_while(|&&c| test(c)).count()
}

fn is_scheme_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-')
}

/// Copies `text`, replacing the matches that `find` reports. At each letter, `find` gets the
/// text and where `scheme://` starts and ends, and returns the end of the match and what
/// replaces it from the end of `scheme://` on, or where to look next.
fn replace_urls(
    text: &str,
    find: impl Fn(&[u8], usize) -> Result<(usize, usize, &'static str), usize>,
) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let next = if b[i].is_ascii_alphabetic() {
            let end = i + run(&b[i..], is_scheme_char);
            if b[end..].starts_with(b"://") {
                match find(b, end + 3) {
                    Ok((kept, matched, instead)) => {
                        out.extend_from_slice(&b[i..kept]);
                        out.extend_from_slice(instead.as_bytes());
                        i = matched;
                        continue;
                    }
                    Err(next) => next,
                }
            } else {
                // A match starting later in this run would need the same `://`.
                end
            }
        } else {
            i + 1
        };
        out.extend_from_slice(&b[i..next]);
        i = next;
    }
    // Only ranges between ASCII characters were dropped, so the text is still UTF-8.
    String::from_utf8(out).unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into())
}

/// Removes what can be a credential from every URL in a message: the user name and
/// password, and a query (Go: `HideCredentials`). It would rather remove too much; an
/// address to compare needs [`clean_address`].
#[must_use]
pub fn hide_credentials(message: &str) -> String {
    // ([a-zA-Z][a-zA-Z0-9+.-]*://)[^/\s]+@  ->  $1
    let without_user = replace_urls(message, |b, start| {
        let end = start + run(&b[start..], |c| c != b'/' && !is_space(c));
        match b[start..end].iter().rposition(|&c| c == b'@') {
            Some(at) if at > 0 => Ok((start, start + at + 1, "")),
            // The stretch may end inside another "://", so look at all of it again. That stays
            // linear: each "://" ends a stretch.
            _ => Err(start),
        }
    });
    // ([a-zA-Z][a-zA-Z0-9+.-]*://[^\s?'"]*\?)[^\s'"]+  ->  $1...
    let quote = |c: u8| c == b'\'' || c == b'"';
    replace_urls(&without_user, |b, start| {
        let mark = start + run(&b[start..], |c| c != b'?' && !is_space(c) && !quote(c));
        if b.get(mark) != Some(&b'?') {
            return Err(mark);
        }
        match run(&b[mark + 1..], |c| !is_space(c) && !quote(c)) {
            0 => Err(mark),
            n => Ok((mark + 1, mark + 1 + n, "...")),
        }
    })
}

/// Removes credentials from the address that a setting's name can contain, as in
/// `http.<address>.proxy` (Go: `CleanName`).
#[must_use]
pub fn clean_name(name: &str) -> String {
    let (Some(first), Some(last)) = (name.find('.'), name.rfind('.')) else {
        return name.to_owned();
    };
    if first >= last || !name.contains("://") {
        return name.to_owned();
    }
    let address = clean_address(&name[first + 1..last]);
    let address = address.split('\0').next().unwrap_or_default();
    format!("{}{address}{}", &name[..=first], &name[last..])
}

/// [`clean_address`] of each line git printed (Go: `cleanAddresses`).
pub(super) fn clean_addresses(out: &str) -> String {
    let out = out.replace("\r\n", "\n");
    let lines: Vec<String> = out
        .trim_end_matches('\n')
        .split('\n')
        .map(clean_address)
        .collect();
    lines.join("\n")
}

/// `([a-zA-Z0-9._*-]{1,100}|\[[0-9a-fA-F:.]{2,45}\])` at the start: its length.
fn server(b: &[u8]) -> Option<usize> {
    if b.first() == Some(&b'[') {
        let n = run(&b[1..], |c| {
            c.is_ascii_hexdigit() || matches!(c, b':' | b'.')
        });
        return ((2..=45).contains(&n) && b.get(n + 1) == Some(&b']')).then_some(n + 2);
    }
    let n = run(b, |c| {
        c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'*' | b'-')
    });
    (1..=100).contains(&n).then_some(n)
}

fn is_user_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-')
}

/// `^(?:[a-zA-Z0-9._+-]{1,64}@)?<server>:` (Go: `scpForm`).
fn is_scp_form(address: &str) -> bool {
    let b = address.as_bytes();
    let user = run(b, is_user_char);
    let host = if (1..=64).contains(&user) && b.get(user) == Some(&b'@') {
        &b[user + 1..]
    } else {
        b
    };
    server(host).is_some_and(|n| host.get(n) == Some(&b':'))
}

/// `^([a-zA-Z][a-zA-Z0-9+.-]*)://` (Go: `scheme`): the scheme.
fn scheme(address: &str) -> Option<&str> {
    let b = address.as_bytes();
    let n = run(b, is_scheme_char);
    let found = b.first()?.is_ascii_alphabetic() && b[n..].starts_with(b"://");
    found.then(|| &address[..n])
}

/// `^([a-zA-Z0-9][a-zA-Z0-9+.-]*)::` (Go: `helper`): git runs `git-remote-<helper>`.
fn helper(address: &str) -> Option<&str> {
    let b = address.as_bytes();
    let n = run(b, is_scheme_char);
    let found = b.first()?.is_ascii_alphanumeric() && b[n..].starts_with(b"::");
    found.then(|| &address[..n])
}

/// `^[a-zA-Z]:[\\/]` (Go: `drivePath`): `C:\x` is no server.
fn is_drive_path(address: &str) -> bool {
    matches!(address.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
}

/// `^[a-zA-Z0-9._+-]{1,64}(:|$)` (Go: `plainUser`).
fn is_plain_user(user: &str) -> bool {
    let b = user.as_bytes();
    let n = run(b, is_user_char);
    (1..=64).contains(&n) && b.get(n).is_none_or(|&c| c == b':')
}

/// The user, and the server with its port and path, of an address in the usual form (Go:
/// `urlForm`, after `scheme://`):
/// `(?:([^/?#\\\s]*)@)?<server>(:[0-9]{1,5})?(/.*)?$`.
fn user_and_place(rest: &str) -> Option<(&str, &str)> {
    let b = rest.as_bytes();
    let stretch = run(b, |c| {
        !matches!(c, b'/' | b'?' | b'#' | b'\\') && !is_space(c)
    });
    // A server holds no "@", so only the last one can end the user name.
    let (user, place) = match rest[..stretch].rfind('@') {
        Some(at) => (&rest[..at], &rest[at + 1..]),
        None => ("", rest),
    };
    let b = place.as_bytes();
    let mut end = server(b)?;
    if b.get(end) == Some(&b':') {
        let digits = run(&b[end + 1..], |c| c.is_ascii_digit());
        if !(1..=5).contains(&digits) {
            return None;
        }
        end += 1 + digits;
    }
    let path = &b[end..];
    let usual = path.is_empty() || (path[0] == b'/' && !path.contains(&b'\n'));
    usual.then_some((user, place))
}

/// Makes an address fit to store, compare and show, without credentials (Go:
/// `CleanAddress`).
///
/// The user name and password of a web address are left out: they don't change where it
/// leads. The password of any other address and a query are left out too, and an address in
/// an unusual form is not repeated at all, because it could pass for one that it only
/// mentions. After those follow a zero byte, which no address contains, and a hash of the
/// whole address, so that two places never look the same.
#[must_use]
pub fn clean_address(address: &str) -> String {
    let hide = |text: &str| format!("{text}\0{}", short_hash(address));
    let unusual = |kind: &str| {
        let kind = kind[..kind.len().min(30)].to_ascii_lowercase();
        hide(&format!("an unusual {kind} address"))
    };
    if let Some(helper) = helper(address) {
        return unusual(helper);
    }
    let Some(scheme) = scheme(address) else {
        // [user@]server:path, or a path if a slash comes before any colon.
        let Some(colon) = address.find(':') else {
            return address.to_owned();
        };
        if address.find('/').is_some_and(|slash| slash < colon) || is_drive_path(address) {
            return address.to_owned();
        }
        // An "@" after the server is a mistyped URL, perhaps with its password.
        if !is_scp_form(address) || address[colon..].contains('@') {
            return unusual("ssh");
        }
        return address.to_owned();
    };
    if scheme.eq_ignore_ascii_case("file") {
        return address.to_owned();
    }
    let Some((user, place)) = user_and_place(&address[scheme.len() + 3..]) else {
        return unusual(scheme);
    };
    let web = ["http", "https", "ftp", "ftps"];
    if web.iter().any(|w| scheme.eq_ignore_ascii_case(w)) {
        return match place.find(['?', '#']) {
            Some(i) => hide(&format!("{scheme}://{}...", &place[..=i])),
            None => format!("{scheme}://{place}"),
        };
    }
    if user.is_empty() {
        return address.to_owned();
    }
    // Git decodes "%2F" to "/" first, and then the server ends there.
    if user.contains(['@', '%']) || !is_plain_user(user) {
        return unusual(scheme);
    }
    match user.split_once(':') {
        Some((name, _password)) => hide(&format!("{scheme}://{name}@{place}")),
        None => address.to_owned(),
    }
}

/// Names the addresses in one field of a route for a sentence (Go: `Places`).
#[must_use]
pub fn places(addresses: &str) -> String {
    if addresses.is_empty() {
        return "nowhere".to_owned();
    }
    list(&addresses.split('\n').collect::<Vec<_>>())
}

/// Joins addresses or names for a sentence, each as [`shown`] makes it (Go: `List`).
#[must_use]
pub fn list<S: AsRef<str>>(items: &[S]) -> String {
    let texts: Vec<String> = items
        .iter()
        .take(MAX_LISTED)
        .map(|item| shown(item.as_ref()))
        .collect();
    let more = match items.len().saturating_sub(MAX_LISTED) {
        0 => String::new(),
        extra => format!(" and {extra} more"),
    };
    texts.join(", ") + &more
}

/// Makes one address or name safe to read (Go: `shown`): characters that are invisible,
/// reorder the text or look like others are spelled out, a very long text loses its middle
/// but never its server, and it says if [`clean_address`] left something out.
fn shown(s: &str) -> String {
    let (s, hash) = match s.split_once('\0') {
        Some((s, hash)) => (s, Some(hash)),
        None => (s, None),
    };
    let mut text = String::with_capacity(s.len());
    for c in s.chars() {
        if (' '..='~').contains(&c) {
            text.push(c);
        } else {
            let _ = write!(text, "\\u{:04x}", u32::from(c));
        }
    }
    if text.trim() != text {
        text = go_quote(&text); // or nobody sees the space
    }
    if text.len() > MAX_SHOWN {
        // Only ASCII is left, so any place is between two characters.
        text = format!(
            "{} ... {}",
            &text[..MAX_SHOWN * 3 / 4],
            &text[text.len() - MAX_SHOWN / 5..]
        );
    }
    if let Some(hash) = hash {
        let _ = write!(text, " (part hidden, see git remote -v: {hash})");
    }
    text
}

#[cfg(test)]
#[path = "address_tests.rs"]
mod tests;
