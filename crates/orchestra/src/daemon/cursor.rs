//! `daemon_cursor.json`, read exactly as Go's `loadCursor` reads it: `json.Unmarshal`
//! into `struct{ Offset *float64 \`json:"offset"\` }`, then `int64(*c.Offset)`.
//!
//! Go's rules, measured with Go 1.27.2 (`daemon_tests::cursor_file_is_read_like_go`):
//! the text must be valid JSON; `null` leaves the offset unset; any other value that
//! isn't an object is an error. A member matches the field when its name is `offset`
//! in any case (Go's `strings.EqualFold`, so `ſ` matches `s`). Each matching member is
//! applied in order: a number sets the offset, `null` unsets it, and any other kind (or
//! a number too large for `f64`) is an error that Go reports at the end, so the whole
//! read fails. Other members are skipped unchecked. An error or no offset means "start
//! at the end of the log".

use crate::gojson::{self, Value};

/// The offset saved in `path`, or `None` when the file is missing or unusable.
pub(super) fn load(path: &str) -> Option<i64> {
    parse(&std::fs::read(path).ok()?)
}

/// The offset in a cursor file's content, or `None` when Go would start at the end.
pub(super) fn parse(data: &[u8]) -> Option<i64> {
    gojson::check_syntax(data).ok()?;
    let mut s = Scan { b: data, pos: 0 };
    s.space();
    if s.peek() != Some(b'{') {
        // `null` leaves the field unset; any other kind is an error.
        return None;
    }
    s.pos += 1;
    s.space();
    let mut offset = None;
    let mut failed = false;
    if s.peek() == Some(b'}') {
        return None;
    }
    loop {
        s.space();
        let key = s.value_span();
        s.space();
        s.pos += 1; // ':'
        s.space();
        let value = s.value_span();
        let name = match &gojson::decode(key) {
            Ok(Value::String(name)) => name.clone(),
            _ => return None,
        };
        if name == "offset" || equal_fold(&name, "offset") {
            match gojson::decode(value) {
                Ok(Value::Number(n)) => offset = Some(n),
                Ok(Value::Null) => offset = None,
                _ => failed = true,
            }
        }
        s.space();
        match s.peek() {
            Some(b',') => s.pos += 1,
            _ => break,
        }
    }
    if failed {
        return None;
    }
    offset.map(go_int64)
}

/// Walks text that already passed [`gojson::check_syntax`].
struct Scan<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Scan<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.pos).copied()
    }

    fn space(&mut self) {
        while let Some(b' ' | b'\t' | b'\r' | b'\n') = self.peek() {
            self.pos += 1;
        }
    }

    /// Skips one value (a string, number, literal, array or object) and returns its
    /// text.
    fn value_span(&mut self) -> &'a [u8] {
        let start = self.pos;
        match self.peek() {
            Some(b'"') => self.skip_string(),
            Some(b'{' | b'[') => {
                let mut depth = 0usize;
                while let Some(c) = self.peek() {
                    match c {
                        b'"' => {
                            self.skip_string();
                            continue;
                        }
                        b'{' | b'[' => depth += 1,
                        b'}' | b']' => {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                self.pos += 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                    self.pos += 1;
                }
            }
            _ => {
                while let Some(c) = self.peek() {
                    if matches!(c, b',' | b'}' | b']' | b':' | b' ' | b'\t' | b'\r' | b'\n') {
                        break;
                    }
                    self.pos += 1;
                }
            }
        }
        &self.b[start.min(self.b.len())..self.pos.min(self.b.len())]
    }

    /// Skips a string, from its opening quote to just after its closing quote.
    fn skip_string(&mut self) {
        self.pos += 1;
        while let Some(c) = self.peek() {
            self.pos += 1;
            match c {
                b'\\' => self.pos += 1,
                b'"' => return,
                _ => {}
            }
        }
    }
}

/// Go's `strings.EqualFold` for a field name made of `a`-`z` (the same rule as
/// `core::config`'s field matching): ASCII letters in any case, and `ſ` (U+017F) for
/// `s` and the Kelvin sign (U+212A) for `k`.
fn equal_fold(name: &str, field: &str) -> bool {
    name.chars().count() == field.chars().count()
        && name.chars().zip(field.chars()).all(|(c, f)| {
            c == f
                || (c.is_ascii() && c.to_ascii_lowercase() == f)
                || (f == 's' && c == '\u{17f}')
                || (f == 'k' && c == '\u{212a}')
        })
}

/// Go's `int64(f)`. Out of range, the result depends on the processor, as in Go: on
/// x86 (`CVTTSD2SQ`) it is the minimum `int64`; on ARM (`FCVTZS`) it saturates, as
/// Rust's `as` does.
fn go_int64(f: f64) -> i64 {
    /// 2^63.
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    if cfg!(any(target_arch = "x86_64", target_arch = "x86")) && !(-LIMIT..LIMIT).contains(&f) {
        return i64::MIN;
    }
    f as i64
}
