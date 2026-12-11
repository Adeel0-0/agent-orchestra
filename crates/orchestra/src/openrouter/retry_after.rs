//! Go's `parseRetryAfter`: a delay in seconds or an HTTP date (Go's `http.ParseTime`).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::client::MAX_RETRY_DELAY;

/// Reads a Retry-After header: delay-seconds (any float; negative means 0, more than 30
/// seconds means 30) or an HTTP date. `None` when it is empty or neither.
#[must_use]
pub fn parse_retry_after(header: &str, now: SystemTime) -> Option<Duration> {
    let header = header.trim();
    if header.is_empty() {
        return None;
    }
    if let Some(f) = go_parse_float(header) {
        return Some(if f.is_nan() || f <= 0.0 {
            Duration::ZERO
        } else if f > MAX_RETRY_DELAY.as_secs_f64() {
            MAX_RETRY_DELAY
        } else {
            // Go: time.Duration(f * float64(time.Second)), which truncates.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            Duration::from_nanos((f * 1e9) as u64)
        });
    }
    let (secs, nanos) = parse_http_time(header)?;
    let at = if secs >= 0 {
        UNIX_EPOCH.checked_add(Duration::new(secs.unsigned_abs(), nanos))?
    } else {
        UNIX_EPOCH
            .checked_sub(Duration::from_secs(secs.unsigned_abs()))?
            .checked_add(Duration::from_nanos(u64::from(nanos)))?
    };
    Some(at.duration_since(now).unwrap_or(Duration::ZERO))
}

/// Go's `strconv.ParseFloat(s, 64)` for decimal text: out-of-range values fail, and
/// `NaN` takes no sign. Hexadecimal floats are not read (see `docs/rust/PORTING.md`).
fn go_parse_float(text: &str) -> Option<f64> {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let lower = unsigned.to_ascii_lowercase();
    let special = lower == "inf" || lower == "infinity";
    if lower == "nan" && unsigned.len() != text.len() {
        return None;
    }
    let f: f64 = text.parse().ok()?;
    if f.is_infinite() && !special {
        return None;
    }
    Some(f)
}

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
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Go's `http.ParseTime`: RFC 1123 with `GMT`, RFC 850 or ANSI C's `asctime`, as Unix
/// seconds and nanoseconds.
fn parse_http_time(text: &str) -> Option<(i64, u32)> {
    parse_rfc1123(text)
        .or_else(|| parse_rfc850(text))
        .or_else(|| parse_ansic(text))
}

/// A cursor over the text, with Go's `time.Parse` pieces.
struct Cursor<'a>(&'a str);

impl Cursor<'_> {
    fn literal(&mut self, lit: &str) -> Option<()> {
        self.0 = self.0.strip_prefix(lit)?;
        Some(())
    }

    /// A name from `names`, without regard to ASCII case (Go: `lookup`).
    fn name(&mut self, names: &[&str]) -> Option<usize> {
        names.iter().position(|name| {
            let ok = self
                .0
                .get(..name.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(name));
            if ok {
                self.0 = &self.0[name.len()..];
            }
            ok
        })
    }

    /// Exactly `n` digits.
    fn fixed(&mut self, n: usize) -> Option<u32> {
        let digits = self.0.get(..n)?;
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        self.0 = &self.0[n..];
        digits.parse().ok()
    }

    /// One or two digits (Go: `getnum(value, false)`).
    fn one_or_two(&mut self) -> Option<u32> {
        let bytes = self.0.as_bytes();
        if !bytes.first()?.is_ascii_digit() {
            return None;
        }
        let n = if bytes.get(1).is_some_and(u8::is_ascii_digit) {
            2
        } else {
            1
        };
        self.fixed(n)
    }

    /// `hh:mm:ss`, then the fraction Go accepts after seconds even when the layout has
    /// none.
    fn clock(&mut self) -> Option<(u32, u32, u32, u32)> {
        let hour = self.fixed(2)?;
        self.literal(":")?;
        let minute = self.fixed(2)?;
        self.literal(":")?;
        let second = self.fixed(2)?;
        let mut nanos = 0;
        if let Some(rest) = self.0.strip_prefix(['.', ',']) {
            let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            if digits > 0 {
                let frac = &rest[..digits];
                let mut scaled = String::from(frac);
                scaled.truncate(9);
                while scaled.len() < 9 {
                    scaled.push('0');
                }
                nanos = scaled.parse().ok()?;
                self.0 = &rest[digits..];
            }
        }
        (hour < 24 && minute < 60 && second < 60).then_some((hour, minute, second, nanos))
    }
}

fn parse_rfc1123(text: &str) -> Option<(i64, u32)> {
    let mut c = Cursor(text);
    c.name(&SHORT_DAYS)?;
    c.literal(", ")?;
    let day = c.fixed(2)?;
    c.literal(" ")?;
    let month = c.name(&MONTHS)?;
    c.literal(" ")?;
    let year = c.fixed(4)?;
    c.literal(" ")?;
    let clock = c.clock()?;
    c.literal(" GMT")?;
    finish(&c, i64::from(year), month, day, clock)
}

fn parse_rfc850(text: &str) -> Option<(i64, u32)> {
    let mut c = Cursor(text);
    c.name(&LONG_DAYS)?;
    c.literal(", ")?;
    let day = c.fixed(2)?;
    c.literal("-")?;
    let month = c.name(&MONTHS)?;
    c.literal("-")?;
    let yy = i64::from(c.fixed(2)?);
    let year = if yy >= 69 { 1900 + yy } else { 2000 + yy };
    c.literal(" ")?;
    let clock = c.clock()?;
    c.literal(" GMT")?;
    finish(&c, year, month, day, clock)
}

fn parse_ansic(text: &str) -> Option<(i64, u32)> {
    let mut c = Cursor(text);
    c.name(&SHORT_DAYS)?;
    c.literal(" ")?;
    let month = c.name(&MONTHS)?;
    c.literal(" ")?;
    if c.0.starts_with(' ') {
        c.0 = &c.0[1..];
    }
    let day = c.one_or_two()?;
    c.literal(" ")?;
    let clock = c.clock()?;
    c.literal(" ")?;
    let year = c.fixed(4)?;
    finish(&c, i64::from(year), month, day, clock)
}

fn finish(
    c: &Cursor<'_>,
    year: i64,
    month: usize,
    day: u32,
    (hour, minute, second, nanos): (u32, u32, u32, u32),
) -> Option<(i64, u32)> {
    if !c.0.is_empty() || day < 1 || day > days_in(month, year) {
        return None;
    }
    let days = days_from_civil(year, month + 1, day);
    let secs = days * 86_400 + i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second);
    Some((secs, nanos))
}

fn days_in(month: usize, year: i64) -> u32 {
    const DAYS: [u32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    if month == 1 && leap {
        29
    } else {
        DAYS.get(month).copied().unwrap_or(0)
    }
}

/// Days since 1970-01-01 (Howard Hinnant's `days_from_civil`).
#[allow(clippy::cast_possible_wrap)]
fn days_from_civil(year: i64, month: usize, day: u32) -> i64 {
    let month = month as i64;
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    /// Go: TestRedactAndRetryAfter (the Retry-After half), plus the other date forms
    /// and edge cases of `strconv.ParseFloat` and `http.ParseTime`.
    #[test]
    fn retry_after_matches_go() {
        // 2026-01-01T00:00:00Z
        let now = at(1_767_225_600);
        let cases: [(&str, Option<Duration>); 18] = [
            ("0", Some(Duration::ZERO)),
            ("1.5", Some(Duration::from_millis(1500))),
            ("-3", Some(Duration::ZERO)),
            ("inf", Some(MAX_RETRY_DELAY)),
            ("+Infinity", Some(MAX_RETRY_DELAY)),
            ("NaN", Some(Duration::ZERO)),
            ("-nan", None),
            ("1e400", None),
            (
                "Thu, 01 Jan 2026 00:00:10 GMT",
                Some(Duration::from_secs(10)),
            ),
            (
                "thu, 01 jan 2026 00:00:10 GMT",
                Some(Duration::from_secs(10)),
            ),
            (
                "Thursday, 01-Jan-26 00:00:10 GMT",
                Some(Duration::from_secs(10)),
            ),
            ("Thu Jan  1 00:00:10 2026", Some(Duration::from_secs(10))),
            (
                "Thu, 01 Jan 2026 00:00:10.5 GMT",
                Some(Duration::from_millis(10_500)),
            ),
            ("Wed, 31 Dec 2025 00:00:00 GMT", Some(Duration::ZERO)),
            ("Thu, 30 Feb 2026 00:00:10 GMT", None),
            ("soon", None),
            ("Thu Jan 1 00:00:10 2026", Some(Duration::from_secs(10))),
            ("+nan", None),
        ];
        for (header, want) in cases {
            assert_eq!(
                parse_retry_after(header, now),
                want,
                "Retry-After {header:?}"
            );
        }
        assert_eq!(parse_retry_after("  ", now), None);
    }
}
