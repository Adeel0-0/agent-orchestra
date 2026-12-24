//! JSON as the OpenRouter player holds it (Go: `pyjson.go` and the helpers at the end
//! of `client.go` and `player.go`). Values are [`Arg`]s: Go's `any` decoded with
//! `UseNumber`, so numbers keep their text and integers are told apart from floats
//! like Python's `json.loads`.

use std::collections::BTreeMap;

use crate::gojson::{self, Value};
use crate::tools::Arg;

/// A JSON object (Go: `map[string]any`).
pub type Object = BTreeMap<String, Arg>;

/// Go's `keyOrder`: message keys in the order Python builds them, so the text the
/// model sees (and the sizes estimated from it) match `json.dumps` of Python's dicts.
/// Other keys follow in byte order.
fn key_rank(key: &str) -> Option<usize> {
    const ORDER: [&str; 13] = [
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
    ORDER.iter().position(|k| *k == key)
}

/// Go's `orderedKeys`.
fn ordered_keys(m: &Object) -> Vec<&String> {
    let mut keys: Vec<&String> = m.keys().collect();
    keys.sort_by(|a, b| match (key_rank(a), key_rank(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.cmp(b),
    });
    keys
}

/// Go's `pyDumps`: like Python's `json.dumps(v, ensure_ascii=ascii)`, with `", "` and
/// `": "` separators and only the escapes Python uses.
#[must_use]
pub fn py_dumps(v: &Arg, ascii: bool) -> String {
    let mut out = String::new();
    write_py(&mut out, v, ascii);
    out
}

fn write_py(out: &mut String, v: &Arg, ascii: bool) {
    match v {
        Arg::Null => out.push_str("null"),
        Arg::Bool(true) => out.push_str("true"),
        Arg::Bool(false) => out.push_str("false"),
        Arg::String(s) => write_py_string(out, s, ascii),
        Arg::Number(text) => out.push_str(text),
        Arg::Float(f) => out.push_str(&py_number(*f)),
        Arg::Int(i) => out.push_str(&i.to_string()),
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

/// Go's `pyNumber`: a whole number below 1e16 without an exponent or fraction,
/// otherwise Go's shortest `%g`.
fn py_number(f: f64) -> String {
    if f == f.trunc() && f.abs() < 1e16 {
        // Go's FormatFloat(f, 'f', -1, 64) of a whole number: its digits.
        format!("{f:.0}")
    } else {
        crate::players::format_g(f)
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
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c if ascii && u32::from(c) >= 0x7f => {
                let mut units = [0_u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Go's `truthy`: Python's `bool()` of a decoded value.
#[must_use]
pub fn truthy(v: Option<&Arg>) -> bool {
    match v {
        None | Some(Arg::Null) => false,
        Some(Arg::Bool(b)) => *b,
        Some(Arg::String(s)) => !s.is_empty(),
        // A number Go can't read as a float64 is truthy, as in Go.
        Some(Arg::Number(text)) => parse_float(text).is_none_or(|f| f != 0.0),
        Some(Arg::Float(f)) => *f != 0.0,
        Some(Arg::Int(i)) => *i != 0,
        Some(Arg::Object(m)) => !m.is_empty(),
        Some(Arg::Array(a)) => !a.is_empty(),
    }
}

/// Go's `pyStr`: Python's `str()` of a decoded value, close enough for messages.
#[must_use]
pub fn py_str(v: &Arg) -> String {
    match v {
        Arg::Null => "None".to_owned(),
        Arg::Bool(true) => "True".to_owned(),
        Arg::Bool(false) => "False".to_owned(),
        Arg::String(s) => s.clone(),
        Arg::Number(text) => text.clone(),
        other => py_dumps(other, false),
    }
}

/// Go's `strconv.ParseFloat(s, 64)` for JSON number text: `None` when it is out of
/// range (Go's `ErrRange`) or not a number.
#[must_use]
pub fn parse_float(text: &str) -> Option<f64> {
    text.parse::<f64>().ok().filter(|f| f.is_finite())
}

/// Go's `strictInt`: Python's `type(v) is int` for a decoded value.
#[must_use]
pub fn strict_int(v: Option<&Arg>) -> Option<i64> {
    match v {
        Some(Arg::Number(text)) if !text.contains(['.', 'e', 'E']) => text.parse().ok(),
        Some(Arg::Int(i)) => Some(*i),
        _ => None,
    }
}

/// Go's `restoreInt`: also an integral float below 2^53.
#[must_use]
#[allow(clippy::cast_possible_truncation)] // the range is checked first
pub fn restore_int(v: Option<&Arg>) -> Option<i64> {
    if let Some(i) = strict_int(v) {
        return Some(i);
    }
    match v {
        Some(Arg::Float(f)) if *f == f.trunc() && f.abs() < 9_007_199_254_740_992.0 => {
            Some(*f as i64)
        }
        _ => None,
    }
}

/// Go's `numberValue`: any JSON number; `allow_bool` counts `true` as 1 like Python.
#[must_use]
#[allow(clippy::cast_precision_loss)] // Go converts the same way
pub fn number_value(v: Option<&Arg>, allow_bool: bool) -> Option<f64> {
    match v {
        Some(Arg::Number(text)) => parse_float(text),
        Some(Arg::Float(f)) => Some(*f),
        Some(Arg::Int(i)) => Some(*i as f64),
        Some(Arg::Bool(b)) if allow_bool => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// Go's `json.Marshal` of a decoded value: keys sorted, `<`, `>` and `&` escaped,
/// numbers as written. `None` for a float that JSON can't hold or a number text that
/// isn't one (Go's `UnsupportedValueError` and invalid `json.Number`).
#[must_use]
pub fn go_marshal(v: &Arg) -> Option<String> {
    let mut out = String::new();
    write_go(&mut out, v, &GO_MARSHAL).then_some(out)
}

/// Go's `players.DumpsJSON` of a decoded value: like Python's `json.dumps(v,
/// ensure_ascii=False)` with sorted keys, and numbers as written.
#[must_use]
pub fn go_dumps(v: &Arg) -> String {
    let mut out = String::new();
    if write_go(&mut out, v, &GO_DUMPS) {
        out
    } else {
        go_v(v) // decoded JSON never gets here
    }
}

/// Go's `%v` of a decoded value: numbers as written, `[a b]`, `map[k:v]` with sorted keys.
#[must_use]
pub fn go_v(v: &Arg) -> String {
    match v {
        Arg::Null => "<nil>".to_owned(),
        Arg::Bool(b) => b.to_string(),
        Arg::String(s) | Arg::Number(s) => s.clone(),
        Arg::Float(f) => crate::players::format_g(*f),
        Arg::Int(i) => i.to_string(),
        Arg::Array(items) => {
            let items: Vec<String> = items.iter().map(go_v).collect();
            format!("[{}]", items.join(" "))
        }
        Arg::Object(m) => {
            let members: Vec<String> = m.iter().map(|(k, v)| format!("{k}:{}", go_v(v))).collect();
            format!("map[{}]", members.join(" "))
        }
    }
}

/// How [`write_go`] writes JSON.
struct Style {
    escape_html: bool,
    comma: &'static str,
    colon: &'static str,
}

const GO_MARSHAL: Style = Style {
    escape_html: true,
    comma: ",",
    colon: ":",
};
const GO_DUMPS: Style = Style {
    escape_html: false,
    comma: ", ",
    colon: ": ",
};

fn write_go(out: &mut String, v: &Arg, style: &Style) -> bool {
    match v {
        Arg::Null => out.push_str("null"),
        Arg::Bool(true) => out.push_str("true"),
        Arg::Bool(false) => out.push_str("false"),
        Arg::String(s) => gojson::encode_string_compact(s, style.escape_html, out),
        Arg::Number(text) => {
            // Go writes an empty json.Number as 0 and refuses one that isn't a number.
            if text.is_empty() {
                out.push('0');
            } else if !text.bytes().any(|b| b.is_ascii_whitespace())
                && matches!(crate::tools::decode(text.as_bytes()), Ok(Arg::Number(_)))
            {
                out.push_str(text);
            } else {
                return false;
            }
        }
        Arg::Float(f) => {
            if gojson::encode_number(*f, out).is_err() {
                return false;
            }
        }
        Arg::Int(i) => out.push_str(&i.to_string()),
        Arg::Object(m) => {
            out.push('{');
            for (i, (k, value)) in m.iter().enumerate() {
                if i > 0 {
                    out.push_str(style.comma);
                }
                gojson::encode_string_compact(k, style.escape_html, out);
                out.push_str(style.colon);
                if !write_go(out, value, style) {
                    return false;
                }
            }
            out.push('}');
        }
        Arg::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(style.comma);
                }
                if !write_go(out, item, style) {
                    return false;
                }
            }
            out.push(']');
        }
    }
    true
}

/// Go's `deepCopy`: a round trip through `json.Marshal` and a `UseNumber` decode, so
/// floats become number text Go would write. `None` for NaN or an infinity, like
/// `json.dumps(allow_nan=False)`.
#[must_use]
pub fn deep_copy(v: &Arg) -> Option<Arg> {
    let text = go_marshal(v)?;
    crate::tools::decode(text.as_bytes()).ok()
}

/// A stored or journaled value as the player holds it: Go decodes saved JSON into
/// `float64`s and its `deepCopy` writes them back as number text, which is what this
/// gives.
#[must_use]
pub fn from_value(v: &Value) -> Arg {
    match v {
        Value::Null => Arg::Null,
        Value::Bool(b) => Arg::Bool(*b),
        Value::Number(f) => {
            let mut text = String::new();
            if gojson::encode_number(*f, &mut text).is_err() {
                return Arg::Float(*f);
            }
            Arg::Number(text)
        }
        Value::String(s) => Arg::String(s.clone()),
        Value::Array(items) => Arg::Array(items.iter().map(from_value).collect()),
        Value::Object(m) => Arg::Object(
            m.iter()
                .map(|(k, value)| (k.clone(), from_value(value)))
                .collect(),
        ),
    }
}

/// A player value as an event or snapshot value. Number text becomes an `f64` (Go
/// keeps the text; see `docs/rust/PORTING.md`); text too large for a finite `f64`
/// stays as a string, since the journal refuses infinities.
#[must_use]
#[allow(clippy::cast_precision_loss)] // see PORTING.md
pub fn to_value(v: &Arg) -> Value {
    match v {
        Arg::Null => Value::Null,
        Arg::Bool(b) => Value::Bool(*b),
        Arg::Number(text) => match text.parse::<f64>() {
            Ok(f) if f.is_finite() => Value::Number(f),
            _ => Value::String(text.clone()),
        },
        Arg::Float(f) => Value::Number(*f),
        Arg::Int(i) => Value::Number(*i as f64),
        Arg::String(s) => Value::String(s.clone()),
        Arg::Array(items) => Value::Array(items.iter().map(to_value).collect()),
        Arg::Object(m) => Value::Object(
            m.iter()
                .map(|(k, value)| (k.clone(), to_value(value)))
                .collect(),
        ),
    }
}

/// An object's members as event data.
#[must_use]
pub fn object_to_map(m: &Object) -> crate::players::Map {
    m.iter().map(|(k, v)| (k.clone(), to_value(v))).collect()
}

/// A string value.
pub fn s(text: impl Into<String>) -> Arg {
    Arg::String(text.into())
}

/// An object from pairs.
pub fn obj<const N: usize>(pairs: [(&str, Arg); N]) -> Arg {
    Arg::Object(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// An object's field, if it is an object (Go: `m[key].(map[string]any)`).
#[must_use]
pub fn as_object(v: Option<&Arg>) -> Option<&Object> {
    match v {
        Some(Arg::Object(m)) => Some(m),
        _ => None,
    }
}

/// A field as text, or `""` (Go: `s, _ := m[key].(string)`).
#[must_use]
pub fn str_of<'a>(m: &'a Object, key: &str) -> &'a str {
    match m.get(key) {
        Some(Arg::String(s)) => s,
        _ => "",
    }
}

/// A field as a list, or none (Go: `l, _ := m[key].([]any)`).
#[must_use]
pub fn list_of<'a>(m: &'a Object, key: &str) -> &'a [Arg] {
    match m.get(key) {
        Some(Arg::Array(items)) => items,
        _ => &[],
    }
}

#[cfg(test)]
#[path = "json_tests.rs"]
mod tests;
