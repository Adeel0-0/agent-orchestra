//! HTTP dates as Go's `net/http` reads and writes them: `http.ParseTime` (Go's
//! `time.Parse` with `TimeFormat`, `RFC850` and `ANSIC`, Go 1.27.2) and
//! `Time.UTC().Format(http.TimeFormat)`.
//!
//! Only whole seconds are returned: Go compares a file's time truncated to seconds,
//! and `t.Unix()` drops the fraction, so a fraction never changes an answer.

/// One element of a Go layout.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    /// Literal text; a space matches one or more spaces (Go's `skip`).
    Text(&'static str),
    /// `Mon`, checked and ignored.
    WeekDay,
    /// `Monday`, checked and ignored.
    LongWeekDay,
    /// `02`: two digits.
    ZeroDay,
    /// `_2`: one or two digits after an optional space.
    UnderDay,
    /// `Jan`.
    Month,
    /// `2006`.
    LongYear,
    /// `06`.
    Year,
    /// `15`: one or two digits.
    Hour,
    /// `04`.
    Minute,
    /// `05`, with an optional fraction after it.
    Second,
    /// `MST`.
    Zone,
}

use Part::{
    Hour, LongWeekDay, LongYear, Minute, Month, Second, Text, UnderDay, WeekDay, Year, ZeroDay,
    Zone,
};

/// `Mon, 02 Jan 2006 15:04:05 GMT`
const TIME_FORMAT: &[Part] = &[
    WeekDay,
    Text(", "),
    ZeroDay,
    Text(" "),
    Month,
    Text(" "),
    LongYear,
    Text(" "),
    Hour,
    Text(":"),
    Minute,
    Text(":"),
    Second,
    Text(" GMT"),
];
/// `Monday, 02-Jan-06 15:04:05 MST`
const RFC850: &[Part] = &[
    LongWeekDay,
    Text(", "),
    ZeroDay,
    Text("-"),
    Month,
    Text("-"),
    Year,
    Text(" "),
    Hour,
    Text(":"),
    Minute,
    Text(":"),
    Second,
    Text(" "),
    Zone,
];
/// `Mon Jan _2 15:04:05 2006`
const ANSIC: &[Part] = &[
    WeekDay,
    Text(" "),
    Month,
    Text(" "),
    UnderDay,
    Text(" "),
    Hour,
    Text(":"),
    Minute,
    Text(":"),
    Second,
    Text(" "),
    LongYear,
];

const SHORT_DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const LONG_DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const SHORT_MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Go's `http.ParseTime`: the Unix seconds of `text`, or `None` where Go fails.
///
/// A zone name in the `RFC850` form is read as UTC, as Go does for every name that
/// isn't the local zone's; see `docs/rust/PORTING.md`.
pub(crate) fn parse_time(text: &str) -> Option<i64> {
    [TIME_FORMAT, RFC850, ANSIC]
        .into_iter()
        .find_map(|layout| parse(layout, text.as_bytes()))
}

/// Go's `parse` for the layouts above.
fn parse(layout: &[Part], mut v: &[u8]) -> Option<i64> {
    let (mut year, mut month, mut day) = (0_i64, 1_i64, 1_i64);
    let (mut hour, mut min, mut sec) = (0_i64, 0_i64, 0_i64);
    for &part in layout {
        v = match part {
            Text(prefix) => skip(v, prefix.as_bytes())?,
            WeekDay => lookup(&SHORT_DAYS, v)?.1,
            LongWeekDay => lookup(&LONG_DAYS, v)?.1,
            Month => {
                let (i, rest) = lookup(&SHORT_MONTHS, v)?;
                month = i64::try_from(i).ok()? + 1;
                rest
            }
            ZeroDay | UnderDay => {
                let v = match (part, v.first()) {
                    (UnderDay, Some(b' ')) => &v[1..],
                    _ => v,
                };
                let rest;
                (day, rest) = getnum(v, part == ZeroDay)?;
                rest
            }
            LongYear => {
                if v.len() < 4 || !v[0].is_ascii_digit() {
                    return None;
                }
                year = atoi(&v[..4])?;
                &v[4..]
            }
            Year => {
                let two = v.get(..2)?;
                let y = atoi(two)?;
                year = if y >= 69 { y + 1900 } else { y + 2000 };
                &v[2..]
            }
            Hour => {
                let rest;
                (hour, rest) = getnum(v, false)?;
                (hour < 24).then_some(rest)?
            }
            Minute => {
                let rest;
                (min, rest) = getnum(v, true)?;
                (min < 60).then_some(rest)?
            }
            Second => {
                let mut rest;
                (sec, rest) = getnum(v, true)?;
                if sec >= 60 {
                    return None;
                }
                // A fraction the layout doesn't name is accepted and dropped.
                if rest.len() >= 2 && matches!(rest[0], b'.' | b',') && rest[1].is_ascii_digit() {
                    let digits = rest[1..].iter().take_while(|b| b.is_ascii_digit()).count();
                    rest = &rest[1 + digits..];
                }
                rest
            }
            Zone => {
                if v.starts_with(b"UTC") {
                    &v[3..]
                } else {
                    &v[zone_length(v)?..]
                }
            }
        };
    }
    if !v.is_empty() || day < 1 || day > days_in(month, year) {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + min * 60 + sec)
}

/// Go's `skip`: the literal text, where a space matches a run of spaces (and the end).
fn skip<'a>(mut v: &'a [u8], mut prefix: &[u8]) -> Option<&'a [u8]> {
    while let Some(&p) = prefix.first() {
        if p == b' ' {
            if v.first().is_some_and(|&c| c != b' ') {
                return None;
            }
            prefix = cut_space(prefix);
            v = cut_space(v);
            continue;
        }
        if v.first() != Some(&p) {
            return None;
        }
        prefix = &prefix[1..];
        v = &v[1..];
    }
    Some(v)
}

fn cut_space(s: &[u8]) -> &[u8] {
    let n = s.iter().take_while(|&&b| b == b' ').count();
    &s[n..]
}

/// Go's `lookup`: the first name that starts `v`, ignoring ASCII case.
fn lookup<'a>(names: &[&str], v: &'a [u8]) -> Option<(usize, &'a [u8])> {
    names.iter().enumerate().find_map(|(i, name)| {
        let head = v.get(..name.len())?;
        head.eq_ignore_ascii_case(name.as_bytes())
            .then(|| (i, &v[name.len()..]))
    })
}

/// Go's `getnum`: one or two digits (`fixed`: exactly two).
fn getnum(s: &[u8], fixed: bool) -> Option<(i64, &[u8])> {
    let first = i64::from(*s.first().filter(|b| b.is_ascii_digit())? - b'0');
    match s.get(1).filter(|b| b.is_ascii_digit()) {
        Some(&second) => Some((first * 10 + i64::from(second - b'0'), &s[2..])),
        None if fixed => None,
        None => Some((first, &s[1..])),
    }
}

/// Go's `atoi` on a few bytes: an optional sign, then digits only (none is 0).
fn atoi(s: &[u8]) -> Option<i64> {
    let (negative, digits) = match s.first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let mut n = 0_i64;
    for &b in digits {
        if !b.is_ascii_digit() {
            return None;
        }
        n = n * 10 + i64::from(b - b'0');
    }
    Some(if negative { -n } else { n })
}

/// Go's `parseTimeZone`: how long the zone name at the start of `v` is.
fn zone_length(v: &[u8]) -> Option<usize> {
    if v.len() < 3 {
        return None;
    }
    if v.starts_with(b"ChST") || v.starts_with(b"MeST") {
        return Some(4);
    }
    if v.starts_with(b"GMT") {
        return Some(3 + signed_offset_length(&v[3..]));
    }
    if matches!(v[0], b'+' | b'-') {
        return Some(signed_offset_length(v)).filter(|&n| n > 0);
    }
    let upper = v
        .iter()
        .take(6)
        .take_while(|b| b.is_ascii_uppercase())
        .count();
    match upper {
        3 => Some(3),
        4 if v[3] == b'T' || v.starts_with(b"WITA") => Some(4),
        5 if v[4] == b'T' => Some(5),
        _ => None,
    }
}

/// Go's `parseSignedOffset`: the length of a sign and a number up to 23, or 0.
fn signed_offset_length(v: &[u8]) -> usize {
    if !matches!(v.first(), Some(b'+' | b'-')) {
        return 0;
    }
    let digits = v[1..].iter().take_while(|b| b.is_ascii_digit()).count();
    let mut n: u64 = 0;
    for &b in &v[1..=digits] {
        n = n.saturating_mul(10).saturating_add(u64::from(b - b'0'));
    }
    if digits == 0 || n > 23 { 0 } else { 1 + digits }
}

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in(month: i64, year: i64) -> i64 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 1970-01-01 to a date of the proleptic Gregorian calendar.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day counted from 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Go's `t.UTC().Format(http.TimeFormat)` for Unix seconds `secs`.
pub(crate) fn format_time(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rest = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let weekday = usize::try_from((days + 4).rem_euclid(7)).unwrap_or(0);
    let month = usize::try_from(month - 1).unwrap_or(0);
    let year = if year < 0 {
        format!("-{:04}", -year)
    } else {
        format!("{year:04}")
    };
    format!(
        "{}, {day:02} {} {year} {:02}:{:02}:{:02} GMT",
        SHORT_DAYS[weekday],
        SHORT_MONTHS[month],
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

#[cfg(test)]
#[path = "httptime_tests.rs"]
mod tests;
