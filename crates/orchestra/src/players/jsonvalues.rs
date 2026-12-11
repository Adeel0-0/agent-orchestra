//! Reading decoded JSON the way the Python mappers read dicts (Go:
//! `internal/players/jsonvalues.go` and `dumps.go`), plus Go's `%v` of a decoded value.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::gojson::{self, Value};

use super::Map;

static EMPTY_MAP: Map = BTreeMap::new();

/// Go's `truthy`: Python's `bool(v)`; a missing value is `nil`.
pub(crate) fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => *n != 0.0,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(members)) => !members.is_empty(),
    }
}

/// Go's `mapOf`: `obj[key]` as an object, or an empty one.
pub(crate) fn map_of<'a>(obj: &'a Map, key: &str) -> &'a Map {
    as_map(obj.get(key)).unwrap_or(&EMPTY_MAP)
}

/// Go's `asMap`: the value as an object, or `None` (Go's nil map).
pub(crate) fn as_map(v: Option<&Value>) -> Option<&Map> {
    match v {
        Some(Value::Object(members)) => Some(members),
        _ => None,
    }
}

/// Go's `listOf` and `asSlice`: the value as a list, or an empty one.
pub(crate) fn list_of<'a>(obj: &'a Map, key: &str) -> &'a [Value] {
    as_slice(obj.get(key))
}

pub(crate) fn as_slice(v: Option<&Value>) -> &[Value] {
    match v {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

/// `v.(string)` with the comma-ok form: the text, or `""`.
pub(crate) fn as_str(v: Option<&Value>) -> &str {
    match v {
        Some(Value::String(s)) => s,
        _ => "",
    }
}

/// Go's `strOf`: `obj[key]` as text, or `def` when it is absent or null.
pub(crate) fn str_of(obj: &Map, key: &str, def: &str) -> String {
    match obj.get(key) {
        None | Some(Value::Null) => def.to_owned(),
        Some(v) => py_str(v),
    }
}

/// Go's `PyStr`: a decoded value formatted like Python's `str()`.
#[must_use]
pub fn py_str(v: &Value) -> String {
    match v {
        Value::Null => "None".to_owned(),
        Value::String(s) => s.clone(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(x) => {
            if *x == x.trunc() && x.abs() < 1e15 {
                go_int64(*x).to_string()
            } else {
                format_g(*x)
            }
        }
        Value::Array(_) | Value::Object(_) => dumps_json(v),
    }
}

/// Go's `intOf` and `asInt64`: a number as a whole number, or 0.
pub(crate) fn int_of(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(x)) => go_int64(*x),
        _ => 0,
    }
}

/// Go's `int64(x)` for a `float64`, as amd64 computes it: the fraction is dropped, and
/// a value outside the `int64` range (or NaN) becomes the smallest `int64`.
#[allow(clippy::cast_possible_truncation)] // the range is checked first
pub(crate) fn go_int64(x: f64) -> i64 {
    // 2^63 is exactly representable; everything from it up is out of range.
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    if x.is_nan() || x >= LIMIT || x < -LIMIT {
        i64::MIN
    } else {
        x as i64
    }
}

/// A whole number as a JSON value (Go keeps an `int64`; JSON numbers here are `f64`).
#[allow(clippy::cast_precision_loss)] // see PORTING.md: "Token counts above 2^53"
pub(crate) fn number(n: i64) -> Value {
    Value::Number(n as f64)
}

/// Go's `orNil`: `""` becomes `null`.
pub(crate) fn or_nil(s: &str) -> Value {
    if s.is_empty() {
        Value::Null
    } else {
        Value::String(s.to_owned())
    }
}

/// Go's `DumpsJSON`: like Python's `json.dumps(v, ensure_ascii=False)`, with sorted keys.
#[must_use]
pub fn dumps_json(v: &Value) -> String {
    let mut out = String::new();
    if gojson::encode(v, &mut out).is_err() {
        // Decoded JSON never holds NaN or an infinity, so this is never reached.
        return go_v(v);
    }
    out
}

/// Go's `strconv.FormatFloat(x, 'g', -1, 64)`: the shortest digits, with an exponent
/// when it is below -4 or from 6 up (`1e-05`, `1.5e+06`).
pub(crate) fn format_g(x: f64) -> String {
    if x.is_nan() {
        return "NaN".to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "+Inf" } else { "-Inf" }.to_owned();
    }
    let text = format!("{x:e}");
    let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
    let exp: i64 = exponent.parse().unwrap_or(0);
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", mantissa),
    };
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let mut out = String::from(sign);
    if !(-4..6).contains(&exp) {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        let _ = write!(out, "e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs());
    } else if exp < 0 {
        out.push_str("0.");
        for _ in 0..(-exp - 1) {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        let int_len = usize::try_from(exp).unwrap_or(0) + 1;
        if digits.len() <= int_len {
            out.push_str(&digits);
            for _ in digits.len()..int_len {
                out.push('0');
            }
        } else {
            out.push_str(&digits[..int_len]);
            out.push('.');
            out.push_str(&digits[int_len..]);
        }
    }
    out
}

/// Go's `unicode.ToLower` (Unicode's simple mapping), as `strings.ToLower` applies it to
/// each character. Rust only has the full mapping, which differs only for `İ`.
pub(crate) fn go_lower_char(c: char) -> char {
    if c == '\u{130}' {
        return 'i';
    }
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(one), None) => one,
        _ => c,
    }
}

/// Go's `fmt.Sprintf("%v", v)` for a decoded JSON value.
pub(crate) fn go_v(v: &Value) -> String {
    let mut out = String::new();
    write_v(v, &mut out);
    out
}

/// What is left to write for [`go_v`]: a value, or text between values.
enum Part<'a> {
    Value(&'a Value),
    Text(&'a str),
}

/// Writes `v` with a work list instead of recursion: output can nest 10000 deep, and a
/// player may run on a small stack.
fn write_v(v: &Value, out: &mut String) {
    let mut work = vec![Part::Value(v)];
    while let Some(part) = work.pop() {
        let value = match part {
            Part::Text(text) => {
                out.push_str(text);
                continue;
            }
            Part::Value(value) => value,
        };
        match value {
            Value::Null => out.push_str("<nil>"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Number(x) => out.push_str(&format_g(*x)),
            Value::String(s) => out.push_str(s),
            Value::Array(items) => {
                out.push('[');
                work.push(Part::Text("]"));
                for (i, item) in items.iter().enumerate().rev() {
                    work.push(Part::Value(item));
                    if i > 0 {
                        work.push(Part::Text(" "));
                    }
                }
            }
            Value::Object(members) => {
                out.push_str("map[");
                work.push(Part::Text("]"));
                for (i, (key, item)) in members.iter().enumerate().rev() {
                    work.push(Part::Value(item));
                    work.push(Part::Text(":"));
                    work.push(Part::Text(key));
                    if i > 0 {
                        work.push(Part::Text(" "));
                    }
                }
            }
        }
    }
}
#[cfg(test)]
#[path = "jsonvalues_tests.rs"]
mod tests;
