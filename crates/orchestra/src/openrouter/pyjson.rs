//! JSON text as the OpenRouter player writes it (Go: `internal/openrouter/pyjson.go`,
//! and the JSON helpers of `client.go`).
//!
//! The player keeps Python's text: `pyDumps` writes like `json.dumps`, with `", "` and
//! `": "`, and message keys in the order Python builds them, so that sizes and the text
//! the model sees match. Request bodies go out with Go's `json.Marshal`.

use std::fmt::Write as _;

use crate::gojson;
use crate::players::jsonvalues::format_g;
use crate::tools::{Arg, Args};

/// Where message keys go (Go: `keyOrder`); other keys follow, sorted.
const KEY_ORDER: [&str; 13] = [
    "role",
    "tool_call_id",
    "content",
    "tool_calls",
    "reasoning_details",
    "reasoning",
    "id",
    "type",
    "function",
    "name",
    "arguments",
    "ok",
    "output",
];

/// An object's keys in Go's `orderedKeys` order.
fn ordered_keys(m: &Args) -> Vec<&String> {
    let mut keys: Vec<&String> = m.keys().collect();
    let rank = |k: &str| KEY_ORDER.iter().position(|o| *o == k);
    // The map is sorted already, so a stable sort keeps the others sorted.
    keys.sort_by(|a, b| match (rank(a), rank(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.cmp(b),
    });
    keys
}

/// Go's `pyDumps`: `v` like Python's `json.dumps(v, ensure_ascii=ascii)`.
pub(crate) fn py_dumps(v: &Arg, ascii: bool) -> String {
    let mut out = String::new();
    write_py(&mut out, v, ascii);
    out
}

fn write_py(out: &mut String, v: &Arg, ascii: bool) {
    match v {
        Arg::Null => out.push_str("null"),
        Arg::Bool(true) => out.push_str("true"),
        Arg::Bool(false) => out.push_str("false"),
        Arg::String(text) => write_py_string(out, text, ascii),
        Arg::Number(text) => out.push_str(text),
        Arg::Float(f) => out.push_str(&py_number(*f)),
        Arg::Int(i) => {
            let _ = write!(out, "{i}");
        }
        Arg::Object(m) => {
            out.push('{');
            for (i, k) in ordered_keys(m).into_iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_py_string(out, k, ascii);
                out.push_str(": ");
                if let Some(value) = m.get(k) {
                    write_py(out, value, ascii);
                }
            }
            out.push('}');
        }
        Arg::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_py(out, item, ascii);
            }
            out.push(']');
        }
    }
}

/// Go's `pyNumber`: integral values below 1e16 in full, others in Go's `'g'` form.
pub(crate) fn py_number(f: f64) -> String {
    if f == f.trunc() && f.abs() < 1e16 {
        // Rust writes integral floats without a fraction, as Go's 'f' with -1 does.
        format!("{f}")
    } else {
        format_g(f)
    }
}

/// Go's `writePyString`.
fn write_py_string(out: &mut String, s: &str, ascii: bool) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            // Go escapes DEL too, where Python wouldn't.
            c if ascii && u32::from(c) >= 0x7f => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Python's `len()` of a `str` (Go: `runeLen`).
pub(crate) fn rune_len(s: &str) -> usize {
    s.chars().count()
}

/// Go's `truthy`: Python's `bool()` for a decoded JSON value; a missing value is false.
pub(crate) fn truthy(v: Option<&Arg>) -> bool {
    match v {
        None | Some(Arg::Null) => false,
        Some(Arg::Bool(b)) => *b,
        Some(Arg::String(s)) => !s.is_empty(),
        // Go: `err != nil || f != 0`; out of range reads as an error, so it is true.
        Some(Arg::Number(text)) => go_parse_float(text).is_none_or(|f| f != 0.0),
        Some(Arg::Float(f)) => *f != 0.0,
        Some(Arg::Int(i)) => *i != 0,
        Some(Arg::Object(m)) => !m.is_empty(),
        Some(Arg::Array(items)) => !items.is_empty(),
    }
}

/// Go's `pyStr`: Python's `str()` for a decoded JSON value.
pub(crate) fn py_str(v: &Arg) -> String {
    match v {
        Arg::Null => "None".to_owned(),
        Arg::Bool(true) => "True".to_owned(),
        Arg::Bool(false) => "False".to_owned(),
        Arg::String(s) | Arg::Number(s) => s.clone(),
        other => py_dumps(other, false),
    }
}

/// A value Go's `json.Marshal` refuses: a NaN or infinite float.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Unencodable;

/// Go's `json.Marshal`: compact, keys sorted by their bytes, `<`, `>` and `&` escaped,
/// numbers as written.
///
/// # Errors
///
/// [`Unencodable`] for a NaN or infinite float, which Go refuses.
pub(crate) fn go_marshal(v: &Arg) -> Result<String, Unencodable> {
    let mut out = String::new();
    marshal_into(&mut out, v)?;
    Ok(out)
}

fn marshal_into(out: &mut String, v: &Arg) -> Result<(), Unencodable> {
    match v {
        Arg::Null => out.push_str("null"),
        Arg::Bool(true) => out.push_str("true"),
        Arg::Bool(false) => out.push_str("false"),
        Arg::String(text) => gojson::encode_string_compact(text, true, out),
        Arg::Number(text) => out.push_str(text),
        Arg::Float(f) => gojson::encode_number(*f, out).map_err(|_| Unencodable)?,
        Arg::Int(i) => {
            let _ = write!(out, "{i}");
        }
        Arg::Object(m) => {
            out.push('{');
            for (i, (k, value)) in m.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                gojson::encode_string_compact(k, true, out);
                out.push(':');
                marshal_into(out, value)?;
            }
            out.push('}');
        }
        Arg::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                marshal_into(out, item)?;
            }
            out.push(']');
        }
    }
    Ok(())
}

/// Go's `strconv.ParseFloat(s, 64)` (Go 1.27.2): decimal and hexadecimal (`0x1p-2`)
/// numbers, `_` between digits, `inf`/`infinity` with a sign and `nan` without one.
/// `None` where Go returns an error, including values too large for `f64`.
pub(crate) fn go_parse_float(s: &str) -> Option<f64> {
    let (negative, body) = match s.as_bytes().first() {
        Some(b'+') => (false, &s[1..]),
        Some(b'-') => (true, &s[1..]),
        _ => (false, s),
    };
    let lower = body.to_ascii_lowercase();
    if lower == "inf" || lower == "infinity" {
        return Some(if negative {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        });
    }
    if lower == "nan" {
        // Go reads "nan" only without a sign.
        return (s.len() == body.len()).then_some(f64::NAN);
    }
    let value = if lower.starts_with("0x") {
        parse_hex_float(&lower[2..])?
    } else {
        parse_decimal(body)?
    };
    if value.is_infinite() {
        return None; // Go: out of range
    }
    Some(if negative { -value } else { value })
}

/// The decimal form, with Go's rule that `_` may only sit between digits.
fn parse_decimal(body: &str) -> Option<f64> {
    if !body
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-' | b'_'))
    {
        return None;
    }
    if body.contains('_') {
        if !underscores_ok(body, |b| b.is_ascii_digit()) {
            return None;
        }
        return body.replace('_', "").parse().ok();
    }
    body.parse().ok()
}

/// Go's `underscoreOK` for a number without its sign: each `_` must sit between two
/// digits of its base (a `_` right after the `0x` prefix is handled by the hex parser).
fn underscores_ok(body: &str, digit: impl Fn(u8) -> bool) -> bool {
    let bytes = body.as_bytes();
    bytes.iter().enumerate().all(|(i, &b)| {
        b != b'_' || (i > 0 && digit(bytes[i - 1]) && bytes.get(i + 1).is_some_and(|&n| digit(n)))
    })
}

/// A hexadecimal float after `0x`: hex digits with an optional `.`, then a required
/// `p` exponent, as Go reads it.
fn parse_hex_float(rest: &str) -> Option<f64> {
    let rest = if rest.starts_with('_') {
        &rest[1..]
    } else {
        rest
    };
    let (mantissa, exponent) = rest.split_once('p')?;
    if !underscores_ok(mantissa, |b| b.is_ascii_hexdigit())
        || !underscores_ok(exponent.trim_start_matches(['+', '-']), |b| {
            b.is_ascii_digit()
        })
    {
        return None;
    }
    let mantissa = mantissa.replace('_', "");
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((&mantissa, ""));
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    let exponent: i32 = exponent.replace('_', "").parse().ok()?;
    let mut value = 0f64;
    for c in whole.chars() {
        value = value * 16.0 + f64::from(c.to_digit(16)?);
    }
    let mut scale = 1f64 / 16.0;
    for c in fraction.chars() {
        value += f64::from(c.to_digit(16)?) * scale;
        scale /= 16.0;
    }
    Some(value * 2f64.powi(exponent))
}

#[cfg(test)]
#[path = "pyjson_tests.rs"]
mod tests;
