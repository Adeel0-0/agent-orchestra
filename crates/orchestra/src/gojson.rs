//! JSON read and written exactly the way the Go store does it.
//!
//! Go reads an event with `json.Unmarshal` into `map[string]any` and writes it back with
//! `pyDumps` (`internal/app/jsonutil.go`): Go's encoder with HTML escaping off, then a
//! space after every `,` and `:` outside strings, like Python's `json.dumps`. A general
//! JSON library would change the text, so this module copies Go's rules instead:
//!
//! - Every number is a `float64` (`f64`), so `1.0` is written `1`, very large integers
//!   lose precision, and numbers beyond `f64` are an error.
//! - Object keys come out sorted by their bytes; when a key repeats, the last one wins.
//! - Invalid UTF-8 and lone UTF-16 surrogates (`\ud800`) become U+FFFD, one per bad byte
//!   or surrogate.
//! - Only `"`, `\`, control characters, U+2028 and U+2029 are escaped.
//! - Arrays and objects may nest 10000 deep.
//!
//! The tests compare with values printed by Go 1.27.2.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};

mod fields;

pub(crate) use fields::Fields;

/// Go's `maxNestingDepth` in `encoding/json`.
const MAX_DEPTH: usize = 10_000;

/// A JSON value as Go's `any` holds it.
///
/// `Clone`, `PartialEq`, `Debug` and `Drop` are written by hand to walk the value with
/// a work list: the derived forms recurse once per level, and Go allows 10000 levels,
/// which overflows a 2 MiB thread stack.
pub enum Value {
    /// `null` (Go's `nil`).
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// Any number (Go's `float64`).
    Number(f64),
    /// A string.
    String(String),
    /// An array (Go's `[]any`).
    Array(Vec<Value>),
    /// An object (Go's `map[string]any`), sorted by key like Go's encoder.
    Object(BTreeMap<String, Value>),
}

impl Value {
    /// The members of an object, or `None` for any other value.
    pub fn into_object(mut self) -> Option<BTreeMap<String, Value>> {
        match &mut self {
            Value::Object(members) => Some(std::mem::take(members)),
            _ => None,
        }
    }
}

impl Drop for Value {
    /// Frees nested values one by one: the default drop would recurse once per level,
    /// and Go allows 10000 levels.
    fn drop(&mut self) {
        let mut pending = Vec::new();
        take_children(self, &mut pending);
        while let Some(mut value) = pending.pop() {
            take_children(&mut value, &mut pending);
        }
    }
}

/// An array or object being copied by [`Value::clone`]: the members still to copy, and
/// the copy so far.
enum CloneFrame<'a> {
    Array(std::slice::Iter<'a, Value>, Vec<Value>),
    Object(
        std::collections::btree_map::Iter<'a, String, Value>,
        String,
        BTreeMap<String, Value>,
    ),
}

impl CloneFrame<'_> {
    fn finish(self) -> Value {
        match self {
            CloneFrame::Array(_, items) => Value::Array(items),
            CloneFrame::Object(_, _, members) => Value::Object(members),
        }
    }
}

/// Copies a scalar, or starts copying an array or object on `stack` (then `None`).
fn clone_or_open<'a>(value: &'a Value, stack: &mut Vec<CloneFrame<'a>>) -> Option<Value> {
    Some(match value {
        Value::Null => Value::Null,
        Value::Bool(b) => Value::Bool(*b),
        Value::Number(n) => Value::Number(*n),
        Value::String(s) => Value::String(s.clone()),
        Value::Array(items) => {
            stack.push(CloneFrame::Array(
                items.iter(),
                Vec::with_capacity(items.len()),
            ));
            return None;
        }
        Value::Object(members) => {
            stack.push(CloneFrame::Object(
                members.iter(),
                String::new(),
                BTreeMap::new(),
            ));
            return None;
        }
    })
}

impl Clone for Value {
    /// Copies nested values one by one (see [`Value`]).
    fn clone(&self) -> Self {
        let mut stack = Vec::new();
        let mut ready = clone_or_open(self, &mut stack);
        loop {
            if let Some(done) = ready.take() {
                match stack.last_mut() {
                    None => return done,
                    Some(CloneFrame::Array(_, items)) => items.push(done),
                    Some(CloneFrame::Object(_, key, members)) => {
                        members.insert(std::mem::take(key), done);
                    }
                }
            }
            let next = match stack.last_mut() {
                None => return Value::Null, // not reached: a finished root returns above
                Some(CloneFrame::Array(items, _)) => items.next(),
                Some(CloneFrame::Object(members, key, _)) => members.next().map(|(k, v)| {
                    k.clone_into(key);
                    v
                }),
            };
            ready = match next {
                Some(child) => clone_or_open(child, &mut stack),
                None => stack.pop().map(CloneFrame::finish),
            };
        }
    }
}

impl PartialEq for Value {
    /// Compares nested values one pair at a time (see [`Value`]), with the derived
    /// rules: numbers compare as `f64` (so NaN differs from itself).
    fn eq(&self, other: &Self) -> bool {
        let mut pending = vec![(self, other)];
        while let Some(pair) = pending.pop() {
            match pair {
                (Value::Null, Value::Null) => {}
                (Value::Bool(a), Value::Bool(b)) if a == b => {}
                (Value::Number(a), Value::Number(b)) if a == b => {}
                (Value::String(a), Value::String(b)) if a == b => {}
                (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
                    pending.extend(a.iter().zip(b));
                }
                (Value::Object(a), Value::Object(b)) if a.len() == b.len() => {
                    for ((ka, va), (kb, vb)) in a.iter().zip(b) {
                        if ka != kb {
                            return false;
                        }
                        pending.push((va, vb));
                    }
                }
                _ => return false,
            }
        }
        true
    }
}

/// What is left to print for [`Value`]'s `Debug`.
enum DebugPart<'a> {
    Value(&'a Value),
    Key(&'a str),
    Text(&'static str),
}

impl fmt::Debug for Value {
    /// The derived form (`Object({"a": Array([Null])})`), printed with a work list (see
    /// [`Value`]).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut work = vec![DebugPart::Value(self)];
        while let Some(part) = work.pop() {
            let value = match part {
                DebugPart::Text(text) => {
                    f.write_str(text)?;
                    continue;
                }
                DebugPart::Key(key) => {
                    write!(f, "{key:?}: ")?;
                    continue;
                }
                DebugPart::Value(value) => value,
            };
            match value {
                Value::Null => f.write_str("Null")?,
                Value::Bool(b) => write!(f, "Bool({b:?})")?,
                Value::Number(n) => write!(f, "Number({n:?})")?,
                Value::String(s) => write!(f, "String({s:?})")?,
                Value::Array(items) => {
                    f.write_str("Array([")?;
                    work.push(DebugPart::Text("])"));
                    for (i, item) in items.iter().enumerate().rev() {
                        work.push(DebugPart::Value(item));
                        if i > 0 {
                            work.push(DebugPart::Text(", "));
                        }
                    }
                }
                Value::Object(members) => {
                    f.write_str("Object({")?;
                    work.push(DebugPart::Text("})"));
                    for (i, (key, item)) in members.iter().enumerate().rev() {
                        work.push(DebugPart::Value(item));
                        work.push(DebugPart::Key(key));
                        if i > 0 {
                            work.push(DebugPart::Text(", "));
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
/// Moves the values inside an array or object into `pending`.
fn take_children(value: &mut Value, pending: &mut Vec<Value>) {
    match value {
        Value::Array(items) => pending.append(items),
        Value::Object(members) => pending.extend(std::mem::take(members).into_values()),
        _ => {}
    }
}

/// The text is not JSON that Go's `json.Unmarshal` accepts as a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodeError {
    /// The byte offset where reading stopped.
    pub offset: usize,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid JSON at byte {}", self.offset)
    }
}

impl std::error::Error for DecodeError {}

/// A number that Go's encoder refuses: NaN or an infinity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnsupportedNumber(pub f64);

impl fmt::Display for UnsupportedNumber {
    // Go: "json: unsupported value: NaN".
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = if self.0.is_nan() {
            "NaN"
        } else if self.0 > 0.0 {
            "+Inf"
        } else {
            "-Inf"
        };
        write!(f, "json: unsupported value: {text}")
    }
}

impl std::error::Error for UnsupportedNumber {}

/// Reads one JSON value, as Go's `json.Unmarshal` into `any` does.
///
/// # Errors
///
/// [`DecodeError`] for anything Go rejects: bad syntax, text after the value, nesting
/// deeper than 10000, or a number too large for `f64`.
pub fn decode(input: &[u8]) -> Result<Value, DecodeError> {
    Decoder::new(input, false).run()
}

/// Checks only the syntax, as Go's `checkValid` does before it decodes anything: unlike
/// [`decode`], a number too large for `f64` is fine here.
///
/// # Errors
///
/// [`DecodeError`] for bad syntax, text after the value, or nesting deeper than 10000.
pub fn check_syntax(input: &[u8]) -> Result<(), DecodeError> {
    Decoder::new(input, true).run().map(drop)
}

/// The `"type"` of a journal payload, as Go reads it into `struct{ Type string }` and
/// ignores the error (`Store.Events`):
///
/// - Text that isn't valid JSON, or isn't an object, gives `""`.
/// - Only top-level members count, and their names match in any ASCII case (`"TYPE"`).
/// - Each matching member with a string value replaces the one before; any other value
///   (`null`, a number, even one too large for `f64`) changes nothing.
pub fn type_field(input: &[u8]) -> String {
    let mut kind = String::new();
    if check_syntax(input).is_err() {
        return kind;
    }
    let mut decoder = Decoder::new(input, true);
    decoder.skip_space();
    if decoder.peek() != Some(b'{') {
        return kind;
    }
    decoder.pos += 1;
    decoder.skip_space();
    if decoder.peek() == Some(b'}') {
        return kind;
    }
    // The syntax was checked, so these reads can't fail; stop quietly if one does.
    loop {
        let Ok(key) = decoder.key() else {
            return kind;
        };
        match decoder.value() {
            Ok(Value::String(ref text)) if key.eq_ignore_ascii_case("type") => {
                kind.clone_from(text);
            }
            Ok(_) => {}
            Err(_) => return kind,
        }
        decoder.skip_space();
        if decoder.peek() != Some(b',') {
            return kind;
        }
        decoder.pos += 1;
    }
}

/// The `"type"` and `"text"` of a journal payload as Go's search reads them with
/// `json.Unmarshal` into `struct{ Type, Text string }` (`conversationText`), or `None`
/// where Go gets an error and skips the event:
///
/// - Text that isn't valid JSON, or a top-level value other than an object or `null`,
///   is an error; `null` gives two empty strings.
/// - Only top-level members count, and their names match in any ASCII case. Each
///   matching member with a string replaces the one before, `null` changes nothing, and
///   any other value is an error (Go keeps decoding, then returns the error).
#[must_use]
pub fn type_and_text(input: &[u8]) -> Option<(String, String)> {
    let mut fields = (String::new(), String::new());
    check_syntax(input).ok()?;
    let mut decoder = Decoder::new(input, true);
    decoder.skip_space();
    match decoder.peek() {
        Some(b'n') => return Some(fields),
        Some(b'{') => decoder.pos += 1,
        _ => return None,
    }
    decoder.skip_space();
    if decoder.peek() == Some(b'}') {
        return Some(fields);
    }
    let mut failed = false;
    // The syntax was checked, so these reads can't fail.
    loop {
        let key = decoder.key().ok()?;
        let value = decoder.value().ok()?;
        let field = if key.eq_ignore_ascii_case("type") {
            Some(&mut fields.0)
        } else if key.eq_ignore_ascii_case("text") {
            Some(&mut fields.1)
        } else {
            None
        };
        if let Some(field) = field {
            match &value {
                Value::String(text) => field.clone_from(text),
                Value::Null => {}
                _ => failed = true,
            }
        }
        decoder.skip_space();
        if decoder.peek() != Some(b',') {
            break;
        }
        decoder.pos += 1;
    }
    (!failed).then_some(fields)
}

/// One unfinished array or object while decoding.
enum Frame {
    Array(Vec<Value>),
    Object(BTreeMap<String, Value>, String),
}

struct Decoder<'a> {
    input: &'a [u8],
    pos: usize,
    /// Accept numbers too large for `f64`, as Go's syntax check does.
    lenient_numbers: bool,
}

impl<'a> Decoder<'a> {
    fn new(input: &'a [u8], lenient_numbers: bool) -> Self {
        Self {
            input,
            pos: 0,
            lenient_numbers,
        }
    }

    fn error<T>(&self) -> Result<T, DecodeError> {
        Err(DecodeError { offset: self.pos })
    }

    fn peek(&self) -> Option<u8> {
        self.input.get(self.pos).copied()
    }

    fn skip_space(&mut self) {
        while let Some(b' ' | b'\t' | b'\r' | b'\n') = self.peek() {
            self.pos += 1;
        }
    }

    /// Consumes `byte` after optional space, or fails.
    fn expect(&mut self, byte: u8) -> Result<(), DecodeError> {
        self.skip_space();
        if self.peek() == Some(byte) {
            self.pos += 1;
            Ok(())
        } else {
            self.error()
        }
    }

    /// One value and nothing after it but space.
    fn run(mut self) -> Result<Value, DecodeError> {
        let value = self.value()?;
        self.skip_space();
        if self.pos == self.input.len() {
            Ok(value)
        } else {
            self.error()
        }
    }

    /// Reads one value without recursion, so deep nesting can't overflow the stack.
    fn value(&mut self) -> Result<Value, DecodeError> {
        let mut stack: Vec<Frame> = Vec::new();
        'value: loop {
            self.skip_space();
            let mut value = match self.peek() {
                Some(open @ (b'[' | b'{')) => {
                    if stack.len() + 1 > MAX_DEPTH {
                        return self.error();
                    }
                    self.pos += 1;
                    self.skip_space();
                    if open == b'[' {
                        if self.peek() == Some(b']') {
                            self.pos += 1;
                            Value::Array(Vec::new())
                        } else {
                            stack.push(Frame::Array(Vec::new()));
                            continue 'value;
                        }
                    } else if self.peek() == Some(b'}') {
                        self.pos += 1;
                        Value::Object(BTreeMap::new())
                    } else {
                        let key = self.key()?;
                        stack.push(Frame::Object(BTreeMap::new(), key));
                        continue 'value;
                    }
                }
                Some(b'"') => Value::String(self.string()?),
                Some(b't') => self.literal(b"true", Value::Bool(true))?,
                Some(b'f') => self.literal(b"false", Value::Bool(false))?,
                Some(b'n') => self.literal(b"null", Value::Null)?,
                Some(b'-' | b'0'..=b'9') => Value::Number(self.number()?),
                _ => return self.error(),
            };
            // Put the finished value into its parent, closing parents that end here.
            loop {
                self.skip_space();
                match stack.last_mut() {
                    None => return Ok(value),
                    Some(Frame::Array(items)) => {
                        items.push(value);
                        match self.peek() {
                            Some(b',') => {
                                self.pos += 1;
                                continue 'value;
                            }
                            Some(b']') => self.pos += 1,
                            _ => return self.error(),
                        }
                    }
                    Some(Frame::Object(members, key)) => {
                        members.insert(std::mem::take(key), value);
                        match self.peek() {
                            Some(b',') => {
                                self.pos += 1;
                                *key = self.key()?;
                                continue 'value;
                            }
                            Some(b'}') => self.pos += 1,
                            _ => return self.error(),
                        }
                    }
                }
                value = match stack.pop() {
                    Some(Frame::Array(items)) => Value::Array(items),
                    Some(Frame::Object(members, _)) => Value::Object(members),
                    None => return self.error(),
                };
            }
        }
    }

    /// An object key and its colon.
    fn key(&mut self) -> Result<String, DecodeError> {
        self.skip_space();
        if self.peek() != Some(b'"') {
            return self.error();
        }
        let key = self.string()?;
        self.expect(b':')?;
        Ok(key)
    }

    fn literal(&mut self, word: &[u8], value: Value) -> Result<Value, DecodeError> {
        if self.input[self.pos..].starts_with(word) {
            self.pos += word.len();
            Ok(value)
        } else {
            self.error()
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.pos;
        while let Some(b'0'..=b'9') = self.peek() {
            self.pos += 1;
        }
        self.pos - start
    }

    /// `-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?`, read as Go's `ParseFloat` does.
    fn number(&mut self) -> Result<f64, DecodeError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return self.error(),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if self.digits() == 0 {
                return self.error();
            }
        }
        if let Some(b'e' | b'E') = self.peek() {
            self.pos += 1;
            if let Some(b'+' | b'-') = self.peek() {
                self.pos += 1;
            }
            if self.digits() == 0 {
                return self.error();
            }
        }
        let text = std::str::from_utf8(&self.input[start..self.pos])
            .map_err(|_| DecodeError { offset: start })?;
        // Rust's parser rounds correctly, like Go's. Go refuses a number that rounds to
        // an infinity; one that rounds to zero is fine.
        match text.parse::<f64>() {
            Ok(n) if n.is_finite() || self.lenient_numbers => Ok(n),
            _ => Err(DecodeError { offset: start }),
        }
    }

    /// Four hex digits after `\u` at `at`, or `None` (Go's `getu4`).
    fn hex4(&self, at: usize) -> Option<u32> {
        let bytes = self.input.get(at..at + 6)?;
        if bytes[0] != b'\\' || bytes[1] != b'u' {
            return None;
        }
        let text = std::str::from_utf8(&bytes[2..]).ok()?;
        if !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(text, 16).ok()
    }

    /// A string, starting at its opening quote (Go's scanner and `unquote`).
    fn string(&mut self) -> Result<String, DecodeError> {
        self.pos += 1;
        let mut out = String::new();
        loop {
            let Some(byte) = self.peek() else {
                return self.error();
            };
            match byte {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => self.escape(&mut out)?,
                0..=0x1f => return self.error(),
                0x20..=0x7f => {
                    out.push(char::from(byte));
                    self.pos += 1;
                }
                _ => self.utf8(&mut out),
            }
        }
    }

    fn escape(&mut self, out: &mut String) -> Result<(), DecodeError> {
        let Some(kind) = self.input.get(self.pos + 1).copied() else {
            return self.error();
        };
        let simple = match kind {
            b'"' => Some('"'),
            b'\\' => Some('\\'),
            b'/' => Some('/'),
            b'b' => Some('\u{8}'),
            b'f' => Some('\u{c}'),
            b'n' => Some('\n'),
            b'r' => Some('\r'),
            b't' => Some('\t'),
            b'u' => None,
            _ => return self.error(),
        };
        if let Some(c) = simple {
            out.push(c);
            self.pos += 2;
            return Ok(());
        }
        let Some(first) = self.hex4(self.pos) else {
            return self.error();
        };
        self.pos += 6;
        if (0xD800..0xE000).contains(&first) {
            // Go joins a high surrogate with a following low one; anything else becomes
            // one U+FFFD, and the next escape is read on its own.
            if let Some(second) = self.hex4(self.pos)
                && (0xD800..0xDC00).contains(&first)
                && (0xDC00..0xE000).contains(&second)
            {
                let joined = 0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00);
                out.push(char::from_u32(joined).unwrap_or(char::REPLACEMENT_CHARACTER));
                self.pos += 6;
            } else {
                out.push(char::REPLACEMENT_CHARACTER);
            }
            return Ok(());
        }
        out.push(char::from_u32(first).unwrap_or(char::REPLACEMENT_CHARACTER));
        Ok(())
    }

    /// One UTF-8 character, or U+FFFD for one bad byte (Go's `utf8.DecodeRune`).
    fn utf8(&mut self, out: &mut String) {
        let rest = &self.input[self.pos..];
        let width = match rest[0] {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => 0,
        };
        if let Some(bytes) = rest.get(..width)
            && width > 0
            && let Ok(text) = std::str::from_utf8(bytes)
        {
            out.push_str(text);
            self.pos += width;
        } else {
            out.push(char::REPLACEMENT_CHARACTER);
            self.pos += 1;
        }
    }
}

/// Writes `value` as Go's `pyDumps` does: Go's encoder without HTML escaping, with
/// Python's `", "` and `": "` separators. It works without recursion, so a value nested
/// 10000 deep can't overflow the stack.
///
/// # Errors
///
/// [`UnsupportedNumber`] for NaN or an infinity, which Go's encoder refuses too.
pub fn encode(value: &Value, out: &mut String) -> Result<(), UnsupportedNumber> {
    encode_work(vec![Work::Value(value)], PY_DUMPS, out)
}

/// Writes `value` as Go's encoder does, with no extra spaces (`,` and `:`). With
/// `escape_html` it is `json.Marshal` (`<`, `>` and `&` become `<`, `>` and
/// `&`); without it, an `Encoder` after `SetEscapeHTML(false)`. The app server
/// writes its responses this way (Go's `writeJSON`).
///
/// # Errors
///
/// [`UnsupportedNumber`] for NaN or an infinity, which Go's encoder refuses too.
pub fn encode_compact(
    value: &Value,
    escape_html: bool,
    out: &mut String,
) -> Result<(), UnsupportedNumber> {
    let style = Style {
        comma: ",",
        colon: ":",
        escape_html,
    };
    encode_work(vec![Work::Value(value)], style, out)
}

/// Separators and escaping for one way of writing JSON.
#[derive(Clone, Copy)]
struct Style {
    comma: &'static str,
    colon: &'static str,
    escape_html: bool,
}

/// Go's `pyDumps`: Python's separators, no HTML escaping.
const PY_DUMPS: Style = Style {
    comma: ", ",
    colon: ": ",
    escape_html: false,
};

/// [`encode`] for an object's members, without copying them into a [`Value`].
///
/// # Errors
///
/// [`UnsupportedNumber`] for NaN or an infinity.
pub fn encode_object(
    members: &BTreeMap<String, Value>,
    out: &mut String,
) -> Result<(), UnsupportedNumber> {
    out.push('{');
    let mut work = vec![Work::Text("}")];
    push_members(members, PY_DUMPS, &mut work);
    encode_work(work, PY_DUMPS, out)
}

/// What is still to be written, last first.
enum Work<'a> {
    Value(&'a Value),
    Key(&'a str),
    Text(&'static str),
}

/// Queues an object's members, after its `{` and before its `}`.
fn push_members<'a>(members: &'a BTreeMap<String, Value>, style: Style, work: &mut Vec<Work<'a>>) {
    for (i, (key, item)) in members.iter().enumerate().rev() {
        work.push(Work::Value(item));
        work.push(Work::Key(key));
        if i > 0 {
            work.push(Work::Text(style.comma));
        }
    }
}

fn encode_work(
    mut work: Vec<Work<'_>>,
    style: Style,
    out: &mut String,
) -> Result<(), UnsupportedNumber> {
    while let Some(next) = work.pop() {
        match next {
            Work::Text(text) => out.push_str(text),
            Work::Key(key) => {
                write_string(key, style.escape_html, out);
                out.push_str(style.colon);
            }
            Work::Value(Value::Null) => out.push_str("null"),
            Work::Value(Value::Bool(true)) => out.push_str("true"),
            Work::Value(Value::Bool(false)) => out.push_str("false"),
            Work::Value(Value::Number(n)) => encode_number(*n, out)?,
            Work::Value(Value::String(s)) => write_string(s, style.escape_html, out),
            Work::Value(Value::Array(items)) => {
                out.push('[');
                work.push(Work::Text("]"));
                for (i, item) in items.iter().enumerate().rev() {
                    work.push(Work::Value(item));
                    if i > 0 {
                        work.push(Work::Text(style.comma));
                    }
                }
            }
            Work::Value(Value::Object(members)) => {
                out.push('{');
                work.push(Work::Text("}"));
                push_members(members, style, &mut work);
            }
        }
    }
    Ok(())
}

/// A string as Go's encoder writes it with HTML escaping off.
pub fn encode_string(text: &str, out: &mut String) {
    write_string(text, false, out);
}

/// A string as Go's encoder writes it; `escape_html` also escapes `<`, `>` and `&`
/// (`json.Marshal`).
pub fn encode_string_compact(text: &str, escape_html: bool, out: &mut String) {
    write_string(text, escape_html, out);
}

fn write_string(text: &str, escape_html: bool, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '<' if escape_html => out.push_str("\\u003c"),
            '>' if escape_html => out.push_str("\\u003e"),
            '&' if escape_html => out.push_str("\\u0026"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0}'..='\u{1f}' => {
                // Writing to a String can't fail.
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(c),
        }
    }
    out.push('"');
}

/// A number as Go's encoder writes a `float64`: the shortest text that reads back the
/// same, with an exponent only below 1e-6 or from 1e21 up (`1e-7`, `1e+21`).
///
/// # Errors
///
/// [`UnsupportedNumber`] for NaN or an infinity.
pub fn encode_number(n: f64, out: &mut String) -> Result<(), UnsupportedNumber> {
    if !n.is_finite() {
        return Err(UnsupportedNumber(n));
    }
    let abs = n.abs();
    if abs != 0.0 && !(1e-6..1e21).contains(&abs) {
        // Rust writes "1.5e-7" and "1e21"; Go writes "1.5e-7" and "1e+21".
        let text = format!("{n:e}");
        let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
        let exponent: i32 = exponent.parse().unwrap_or(0);
        out.push_str(mantissa);
        let _ = if exponent < 0 {
            write!(out, "e-{}", -exponent)
        } else {
            write!(out, "e+{exponent:02}")
        };
    } else {
        let _ = write!(out, "{n}");
    }
    Ok(())
}

#[cfg(test)]
#[path = "gojson_tests.rs"]
mod tests;
