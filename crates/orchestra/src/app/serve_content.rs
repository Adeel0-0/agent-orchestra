//! Go's `http.ServeContent` (`net/http/fs.go`, Go 1.27.2) for the UI files and the
//! stored attachments.
//!
//! The UI files come from Go's `embed.FS`, which has no modification time: for them
//! `Last-Modified` is never sent, the date conditions (`If-Modified-Since`,
//! `If-Unmodified-Since`) never apply and any `If-Range` makes Go ignore the `Range`.
//! Attachments have their file's time, and dates are read as Go's `http.ParseTime`
//! reads them. The server sets no `ETag`, so an `If-Match` without `*` fails.
//! Everything else follows Go: preconditions, a single byte range, at most 200
//! ranges, and `HEAD`. Go 1.27.2 (measured with a scratch program) answers a `Range`
//! with more than one range with the whole file, so no multipart answer is ever sent.

use axum::body::Bytes;

use super::gohttp::{Headers, Response, trim_ascii};
use super::httptime::{format_time, parse_time};

/// A file's modification time, in whole seconds (Go truncates it, and a fraction never
/// changes an answer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ModTime {
    /// Unix seconds, rounded down.
    pub secs: i64,
    /// Exactly the Unix epoch, which Go treats like no time at all (`isZeroTime`).
    pub epoch: bool,
}

impl ModTime {
    /// The time of a file's metadata, as Go's `FileInfo.ModTime`.
    pub(crate) fn of(time: std::time::SystemTime) -> Self {
        match time.duration_since(std::time::UNIX_EPOCH) {
            Ok(after) => Self {
                secs: i64::try_from(after.as_secs()).unwrap_or(i64::MAX),
                epoch: after.is_zero(),
            },
            Err(before) => {
                let before = before.duration();
                let whole = i64::try_from(before.as_secs()).unwrap_or(i64::MAX);
                let secs = if before.subsec_nanos() > 0 {
                    -whole - 1
                } else {
                    -whole
                };
                Self { secs, epoch: false }
            }
        }
    }

    /// The seconds unless Go's `isZeroTime(modtime)`.
    fn known(modtime: Option<Self>) -> Option<i64> {
        modtime.filter(|m| !m.epoch).map(|m| m.secs)
    }
}

/// Go's `defaultMaxContentRanges`: a `Range` with more ranges is ignored.
const MAX_RANGES: usize = 200;

/// One byte range to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ByteRange {
    pub start: u64,
    pub length: u64,
}

impl ByteRange {
    /// Go computes the end with int64, so an empty range at 0 ends at -1.
    fn content_range(self, size: u64) -> String {
        let end = i128::from(self.start) + i128::from(self.length) - 1;
        format!("bytes {}-{end}/{size}", self.start)
    }
}

/// Why a `Range` header can't be served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RangeError {
    /// Go's "invalid range".
    Invalid,
    /// Go's `errNoOverlap`: "invalid range: failed to overlap".
    NoOverlap,
}

impl RangeError {
    fn text(self) -> &'static str {
        match self {
            Self::Invalid => "invalid range",
            Self::NoOverlap => "invalid range: failed to overlap",
        }
    }
}

/// Go's `serveContent`, writing into `resp`, whose `Content-Type` the caller has set.
/// `None` is Go's zero modification time.
pub(crate) fn serve_content(
    resp: &mut Response,
    method: &str,
    headers: &Headers,
    content: &Bytes,
    modtime: Option<ModTime>,
) {
    if let Some(secs) = ModTime::known(modtime) {
        resp.set_header("Last-Modified", format_time(secs));
    }
    let Some(range_header) = check_preconditions(resp, method, headers, modtime) else {
        return;
    };
    let size = content.len() as u64;
    let mut ranges = match parse_range(&range_header, size) {
        Ok(ranges) => ranges,
        Err(RangeError::NoOverlap) if size == 0 => Vec::new(),
        Err(err) => {
            if err == RangeError::NoOverlap {
                resp.set_header("Content-Range", format!("bytes */{size}"));
            }
            serve_error(resp, err.text(), 416);
            return;
        }
    };
    if ranges.iter().map(|r| r.length).sum::<u64>() > size {
        ranges.clear();
    }
    // Go 1.27.2 sends the whole file for several ranges, as for none.
    let (status, body) = if let [one] = ranges.as_slice() {
        resp.set_header("Content-Range", one.content_range(size));
        (206, slice(content, *one))
    } else {
        (200, content.clone())
    };
    resp.set_header("Accept-Ranges", "bytes");
    resp.set_header("Content-Length", body.len().to_string());
    resp.status = status;
    if method != "HEAD" {
        resp.body = body;
    }
}

/// The bytes of `range`, sharing `content`'s buffer.
fn slice(content: &Bytes, range: ByteRange) -> Bytes {
    // Ranges come from parse_range, so they lie inside the content; anything else is
    // clamped rather than trusted.
    let start = usize::try_from(range.start).map_or(content.len(), |n| n.min(content.len()));
    let end = usize::try_from(range.start + range.length)
        .map_or(content.len(), |n| n.min(content.len()))
        .max(start);
    content.slice(start..end)
}

/// Go's `serveError`: with the module's Go version (1.22), Go keeps `Cache-Control`
/// and the other cache headers (GODEBUG `httpservecontentkeepheaders=1`), then calls
/// `http.Error`.
fn serve_error(resp: &mut Response, text: &str, status: u16) {
    resp.error(text, status);
}

/// Go's `checkPreconditions` with no ETag. `None` means the response (304 or 412) is
/// complete; otherwise the `Range` header to use.
fn check_preconditions(
    resp: &mut Response,
    method: &str,
    headers: &Headers,
    modtime: Option<ModTime>,
) -> Option<String> {
    let get_or_head = method == "GET" || method == "HEAD";
    let mut cond = check_if_match(&header_text(headers, "if-match"));
    if cond == Cond::None {
        cond = check_if_unmodified_since(headers, modtime);
    }
    if cond == Cond::False {
        resp.status = 412;
        return None;
    }
    let not_modified = match check_if_none_match(&header_text(headers, "if-none-match")) {
        Cond::False if !get_or_head => {
            resp.status = 412;
            return None;
        }
        Cond::False => true,
        Cond::None => get_or_head && check_if_modified_since(headers, modtime) == Cond::False,
        Cond::True => false,
    };
    if not_modified {
        // Go's writeNotModified (Last-Modified stays: there is no ETag).
        resp.remove_header("Content-Type");
        resp.remove_header("Content-Length");
        resp.remove_header("Content-Encoding");
        resp.status = 304;
        return None;
    }
    let range = header_text(headers, "range");
    if !range.is_empty() && get_or_head && check_if_range(headers, modtime) == Cond::False {
        return Some(String::new());
    }
    Some(range)
}

/// A date condition: `None` without a usable time or date, else whether the file's
/// time is at or before the date.
fn not_after(headers: &Headers, name: &str, modtime: Option<ModTime>) -> Option<bool> {
    let value = header_text(headers, name);
    let secs = ModTime::known(modtime).filter(|_| !value.is_empty())?;
    parse_time(&value).map(|t| secs <= t)
}

/// Go's `checkIfUnmodifiedSince`.
fn check_if_unmodified_since(headers: &Headers, modtime: Option<ModTime>) -> Cond {
    match not_after(headers, "if-unmodified-since", modtime) {
        None => Cond::None,
        Some(true) => Cond::True,
        Some(false) => Cond::False,
    }
}

/// Go's `checkIfModifiedSince`, for `GET` and `HEAD`.
fn check_if_modified_since(headers: &Headers, modtime: Option<ModTime>) -> Cond {
    match not_after(headers, "if-modified-since", modtime) {
        None => Cond::None,
        Some(true) => Cond::False,
        Some(false) => Cond::True,
    }
}

/// Go's `checkIfRange`, for `GET` and `HEAD`, with no ETag: a tag never matches, and a
/// date matches the file's time to the second. Without a time (Go's zero time, not
/// the epoch) any value fails.
fn check_if_range(headers: &Headers, modtime: Option<ModTime>) -> Cond {
    let value = header_text(headers, "if-range");
    if value.is_empty() {
        return Cond::None;
    }
    if scan_etag(&value).is_some() {
        return Cond::False;
    }
    match (modtime, parse_time(&value)) {
        (Some(m), Some(t)) if m.secs == t => Cond::True,
        _ => Cond::False,
    }
}

/// A header's first value as Go's string (bytes that aren't UTF-8 kept as U+FFFD,
/// which no comparison here accepts anyway).
fn header_text(headers: &Headers, name: &str) -> String {
    String::from_utf8_lossy(headers.get(name)).into_owned()
}

#[derive(Debug, PartialEq, Eq)]
enum Cond {
    None,
    True,
    False,
}

/// Go's `checkIfMatch` with no ETag: `*` matches, anything else fails.
fn check_if_match(value: &str) -> Cond {
    if value.is_empty() {
        return Cond::None;
    }
    let mut rest = value;
    loop {
        rest = trim_ascii(rest);
        if rest.is_empty() {
            break;
        }
        if let Some(after) = rest.strip_prefix(',') {
            rest = after;
            continue;
        }
        if rest.starts_with('*') {
            return Cond::True;
        }
        match scan_etag(rest) {
            // An ETag never strongly matches the empty ETag.
            Some((_, remain)) => rest = remain,
            None => break,
        }
    }
    Cond::False
}

/// Go's `checkIfNoneMatch` with no ETag: `*` fails the request, a list of tags passes.
fn check_if_none_match(value: &str) -> Cond {
    if value.is_empty() {
        return Cond::None;
    }
    let mut rest = value;
    loop {
        rest = trim_ascii(rest);
        if rest.is_empty() {
            break;
        }
        if let Some(after) = rest.strip_prefix(',') {
            rest = after;
            continue;
        }
        if rest.starts_with('*') {
            return Cond::False;
        }
        match scan_etag(rest) {
            // A tag weakly matches the empty ETag only if it is empty itself, which a
            // scanned tag never is.
            Some((_, remain)) => rest = remain,
            None => break,
        }
    }
    Cond::True
}

/// Go's `scanETag`: a `"tag"` or `W/"tag"` at the start, and what follows.
fn scan_etag(s: &str) -> Option<(&str, &str)> {
    let s = trim_ascii(s);
    let start = if s.starts_with("W/") { 2 } else { 0 };
    let bytes = s.as_bytes();
    if bytes.len() - start < 2 || bytes[start] != b'"' {
        return None;
    }
    for (i, &c) in bytes.iter().enumerate().skip(start + 1) {
        match c {
            0x21 | 0x23..=0x7e | 0x80..=0xff => {}
            b'"' => return Some((&s[..=i], &s[i + 1..])),
            _ => return None,
        }
    }
    None
}

/// Go's `parseRange`.
pub(crate) fn parse_range(s: &str, size: u64) -> Result<Vec<ByteRange>, RangeError> {
    if s.is_empty() {
        return Ok(Vec::new());
    }
    let Some(spec) = s.strip_prefix("bytes=") else {
        return Err(RangeError::Invalid);
    };
    if spec.matches(',').count() + 1 > MAX_RANGES {
        return Ok(Vec::new());
    }
    let mut ranges = Vec::new();
    let mut no_overlap = false;
    for part in spec.split(',') {
        let part = trim_ascii(part);
        if part.is_empty() {
            continue;
        }
        let (start, end) = part.split_once('-').ok_or(RangeError::Invalid)?;
        let (start, end) = (trim_ascii(start), trim_ascii(end));
        if start.is_empty() {
            if end.is_empty() || end.starts_with('-') {
                return Err(RangeError::Invalid);
            }
            let n = go_parse_int(end)
                .and_then(|n| u64::try_from(n).ok())
                .ok_or(RangeError::Invalid)?
                .min(size);
            ranges.push(ByteRange {
                start: size - n,
                length: n,
            });
            continue;
        }
        let first = go_parse_int(start)
            .and_then(|n| u64::try_from(n).ok())
            .ok_or(RangeError::Invalid)?;
        if first >= size {
            no_overlap = true;
            continue;
        }
        let length = if end.is_empty() {
            size - first
        } else {
            let last = go_parse_int(end).ok_or(RangeError::Invalid)?;
            // `first` came from an i64, so it converts back.
            let Ok(last) = u64::try_from(last) else {
                return Err(RangeError::Invalid);
            };
            if first > last {
                return Err(RangeError::Invalid);
            }
            last.min(size - 1) - first + 1
        };
        ranges.push(ByteRange {
            start: first,
            length,
        });
    }
    if no_overlap && ranges.is_empty() {
        return Err(RangeError::NoOverlap);
    }
    Ok(ranges)
}

/// Go's `strconv.ParseInt(s, 10, 64)`: an optional sign, then ASCII digits only.
fn go_parse_int(s: &str) -> Option<i64> {
    let (negative, digits) = match s.as_bytes().first()? {
        b'+' => (false, &s[1..]),
        b'-' => (true, &s[1..]),
        _ => (false, s),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let magnitude: i128 = digits.parse().ok()?;
    let value = if negative { -magnitude } else { magnitude };
    i64::try_from(value).ok()
}

#[cfg(test)]
#[path = "serve_content_tests.rs"]
mod tests;
