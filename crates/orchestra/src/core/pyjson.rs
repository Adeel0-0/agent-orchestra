//! JSON written the way Python's `json.dumps` does by default (Go: `internal/pyjson`):
//! `", "` and `": "` separators, non-ASCII characters escaped as `\uXXXX`
//! (`ensure_ascii`), and no HTML escaping. Go, and before it Python, append such lines to
//! the same `events.jsonl`; readers parse JSON, so this is cosmetic compatibility.
//!
//! Go builds the text in two steps, and so does this module, to keep Go's quirks:
//!
//! 1. Go's encoder writes the value (HTML escaping off): only `"`, `\`, control
//!    characters, U+2028 and U+2029 are escaped, numbers follow Go's `float64` rules,
//!    and [`marshal_indent`] indents by two spaces with `": "` after keys.
//! 2. [`marshal`] adds a space after every `,` and `:` outside strings. Both then escape
//!    every other non-ASCII character, a character outside the BMP as a surrogate pair.
//!    U+FFFD is left as it is (Go's `utf8.RuneError` check), unlike Python.
//!
//! Go's encoder reads Go values; here the caller builds a [`Value`] with the same shape:
//! struct fields in declaration order ([`Value::Object`]) and Go maps sorted by key
//! ([`Value::sorted_object`]). Like Go's encoder, it refuses NaN, infinities and nesting
//! deeper than 10000. The tests compare with text printed by Go 1.27.2.

use std::collections::{BTreeMap, btree_map};
use std::fmt::{self, Write as _};

use crate::gojson;
pub use crate::gojson::UnsupportedNumber;

/// Go's encoder's `maxNestingDepth`.
const MAX_DEPTH: usize = 10_000;

/// Go's encoder refused the value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MarshalError {
    /// NaN or an infinity: `json: unsupported value: NaN`.
    Unsupported(UnsupportedNumber),
    /// Arrays and objects nested more than 10000 deep: `exceeded max depth`.
    TooDeep,
}

impl fmt::Display for MarshalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(err) => err.fmt(f),
            Self::TooDeep => f.write_str("exceeded max depth"),
        }
    }
}

impl std::error::Error for MarshalError {}

impl From<UnsupportedNumber> for MarshalError {
    fn from(err: UnsupportedNumber) -> Self {
        Self::Unsupported(err)
    }
}

/// A value to write, shaped like the Go value Go's encoder would read.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// `null` (a nil pointer, slice or map).
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A Go integer, written as plain digits.
    Int(i64),
    /// A Go `float64`.
    Float(f64),
    /// A string.
    String(String),
    /// An array (a Go slice).
    Array(Vec<Value>),
    /// An object, written in this order (a Go struct).
    Object(Vec<(String, Value)>),
}

impl Value {
    /// An object written like a Go map: sorted by the keys' bytes, and when a key repeats,
    /// the last value wins.
    pub fn sorted_object(members: impl IntoIterator<Item = (String, Value)>) -> Self {
        let map: BTreeMap<String, Value> = members.into_iter().collect();
        Value::Object(map.into_iter().collect())
    }
}

impl Drop for Value {
    /// Frees nested values one by one: the default drop would recurse once per level, and
    /// a value read by `gojson` may nest 10000 deep.
    fn drop(&mut self) {
        let mut pending = Vec::new();
        take_children(self, &mut pending);
        while let Some(mut value) = pending.pop() {
            take_children(&mut value, &mut pending);
        }
    }
}

/// Moves the values inside an array or object into `pending`.
fn take_children(value: &mut Value, pending: &mut Vec<Value>) {
    match value {
        Value::Array(items) => pending.append(items),
        Value::Object(members) => {
            pending.extend(std::mem::take(members).into_iter().map(|(_, v)| v))
        }
        _ => {}
    }
}

/// One unfinished array or object while converting a `gojson` value.
enum Partial<'a> {
    Array(Vec<Value>, std::slice::Iter<'a, gojson::Value>),
    Object(
        Vec<(String, Value)>,
        btree_map::Iter<'a, String, gojson::Value>,
        String,
    ),
}

impl From<&gojson::Value> for Value {
    /// The value as Go's encoder sees an `any` read by `json.Unmarshal`: numbers are
    /// `float64` and object keys are sorted. Works without recursion.
    fn from(value: &gojson::Value) -> Self {
        let mut stack: Vec<Partial<'_>> = Vec::new();
        let mut next = Some(value);
        loop {
            // Convert `next`, or open it when it is a container.
            let mut done = match next.take() {
                Some(gojson::Value::Array(items)) => {
                    stack.push(Partial::Array(
                        Vec::with_capacity(items.len()),
                        items.iter(),
                    ));
                    None
                }
                Some(gojson::Value::Object(members)) => {
                    stack.push(Partial::Object(
                        Vec::with_capacity(members.len()),
                        members.iter(),
                        String::new(),
                    ));
                    None
                }
                Some(scalar) => Some(scalar_value(scalar)),
                None => None,
            };
            // Hand finished values to their parents, closing parents that are complete.
            loop {
                let Some(top) = stack.last_mut() else {
                    return done.unwrap_or(Value::Null);
                };
                match top {
                    Partial::Array(items, rest) => {
                        if let Some(value) = done.take() {
                            items.push(value);
                        }
                        if let Some(child) = rest.next() {
                            next = Some(child);
                            break;
                        }
                    }
                    Partial::Object(members, rest, key) => {
                        if let Some(value) = done.take() {
                            members.push((std::mem::take(key), value));
                        }
                        if let Some((child_key, child)) = rest.next() {
                            key.clone_from(child_key);
                            next = Some(child);
                            break;
                        }
                    }
                }
                done = match stack.pop() {
                    Some(Partial::Array(items, _)) => Some(Value::Array(items)),
                    Some(Partial::Object(members, _, _)) => Some(Value::Object(members)),
                    None => None,
                };
            }
        }
    }
}

/// A `gojson` value that holds no other values.
fn scalar_value(value: &gojson::Value) -> Value {
    match value {
        gojson::Value::Bool(b) => Value::Bool(*b),
        gojson::Value::Number(n) => Value::Float(*n),
        gojson::Value::String(text) => Value::String(text.clone()),
        gojson::Value::Null | gojson::Value::Array(_) | gojson::Value::Object(_) => Value::Null,
    }
}

/// `json.dumps(v)`: Go's compact text with a space after each `,` and `:` outside
/// strings, and non-ASCII characters escaped.
///
/// # Errors
///
/// [`MarshalError`] for NaN or an infinity, or nesting deeper than 10000, which Go's
/// encoder refuses. The first one in the text is reported.
pub fn marshal(value: &Value) -> Result<String, MarshalError> {
    Ok(pythonize(&go_encode(value, false)?))
}

/// `json.dumps(v, indent=2)`: one item per line, `,` at line ends and `": "` after keys.
/// Empty arrays and objects stay `[]` and `{}`.
///
/// # Errors
///
/// [`MarshalError`], as for [`marshal`].
pub fn marshal_indent(value: &Value) -> Result<String, MarshalError> {
    Ok(ascii_only(&go_encode(value, true)?))
}

/// What is still to be written, last first.
enum Work<'a> {
    Value(&'a Value, usize),
    Key(&'a str),
    Text(&'static str),
    /// A line break and the indent for this depth (only when indenting).
    Line(usize),
}

/// The text Go's encoder writes (HTML escaping off), compact or indented by two spaces.
/// It works without recursion.
fn go_encode(value: &Value, indent: bool) -> Result<String, MarshalError> {
    let mut out = String::new();
    let mut work = vec![Work::Value(value, 0)];
    let (comma, colon) = if indent { (",", ": ") } else { (",", ":") };
    while let Some(next) = work.pop() {
        match next {
            Work::Text(text) => out.push_str(text),
            Work::Line(depth) => {
                out.push('\n');
                for _ in 0..depth {
                    out.push_str("  ");
                }
            }
            Work::Key(key) => {
                gojson::encode_string(key, &mut out);
                out.push_str(colon);
            }
            Work::Value(Value::Null, _) => out.push_str("null"),
            Work::Value(Value::Bool(true), _) => out.push_str("true"),
            Work::Value(Value::Bool(false), _) => out.push_str("false"),
            Work::Value(Value::Int(n), _) => {
                // Writing to a String can't fail.
                let _ = write!(out, "{n}");
            }
            Work::Value(Value::Float(n), _) => gojson::encode_number(*n, &mut out)?,
            Work::Value(Value::String(text), _) => gojson::encode_string(text, &mut out),
            Work::Value(Value::Array(items), depth) => {
                if depth >= MAX_DEPTH {
                    return Err(MarshalError::TooDeep);
                }
                out.push('[');
                work.push(Work::Text("]"));
                if indent && !items.is_empty() {
                    work.push(Work::Line(depth));
                }
                for (i, item) in items.iter().enumerate().rev() {
                    work.push(Work::Value(item, depth + 1));
                    if indent {
                        work.push(Work::Line(depth + 1));
                    }
                    if i > 0 {
                        work.push(Work::Text(comma));
                    }
                }
            }
            Work::Value(Value::Object(members), depth) => {
                if depth >= MAX_DEPTH {
                    return Err(MarshalError::TooDeep);
                }
                out.push('{');
                work.push(Work::Text("}"));
                if indent && !members.is_empty() {
                    work.push(Work::Line(depth));
                }
                for (i, (key, item)) in members.iter().enumerate().rev() {
                    work.push(Work::Value(item, depth + 1));
                    work.push(Work::Key(key));
                    if indent {
                        work.push(Work::Line(depth + 1));
                    }
                    if i > 0 {
                        work.push(Work::Text(comma));
                    }
                }
            }
        }
    }
    Ok(out)
}

/// Go's `pythonize`: a space after every structural `,` and `:` outside strings, and
/// non-ASCII characters escaped.
fn pythonize(compact: &str) -> String {
    let mut out = String::with_capacity(compact.len() + compact.len() / 8);
    let (mut in_string, mut escaped) = (false, false);
    for c in compact.chars() {
        if !c.is_ascii() {
            append_escaped_rune(&mut out, c);
            continue;
        }
        out.push(c);
        if in_string && escaped {
            escaped = false;
        } else if in_string && c == '\\' {
            escaped = true;
        } else if c == '"' {
            in_string = !in_string;
        } else if !in_string && (c == ',' || c == ':') {
            out.push(' ');
        }
    }
    out
}

/// Go's `asciiOnly`: non-ASCII characters escaped.
fn ascii_only(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            append_escaped_rune(&mut out, c);
        }
    }
    out
}

/// Go's `appendEscapedRune`. Non-ASCII only appears inside JSON strings, so escaping it
/// is always valid. U+FFFD stays as it is: Go compares with `utf8.RuneError`.
fn append_escaped_rune(out: &mut String, c: char) {
    if c == char::REPLACEMENT_CHARACTER {
        out.push(c);
        return;
    }
    let mut units = [0_u16; 2];
    for unit in c.encode_utf16(&mut units) {
        // Writing to a String can't fail.
        let _ = write!(out, "\\u{unit:04x}");
    }
}

#[cfg(test)]
#[path = "pyjson_tests.rs"]
mod tests;
