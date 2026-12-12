//! Tool arguments as Go holds them: JSON decoded into `any` with `UseNumber`, so
//! integers and floats are told apart like Python's `json.loads`.

use std::collections::BTreeMap;
use std::fmt;

/// The arguments of one tool call (Go: `map[string]any`).
pub type Args = BTreeMap<String, Arg>;

/// One argument value (Go: `any` from a `json.Decoder` with `UseNumber`, or a Go value
/// set by the caller).
#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A JSON number, as written (Go: `json.Number`).
    Number(String),
    /// A Go integer set by the caller.
    Int(i64),
    /// A Go `float64` set by the caller.
    Float(f64),
    /// A string.
    String(String),
    /// An array.
    Array(Vec<Arg>),
    /// An object; a repeated key keeps its last value.
    Object(Args),
}

/// Text that isn't one JSON value, or is nested too deeply. The text says where; it is
/// not Go's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodeError {
    at: usize,
    too_deep: bool,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.too_deep {
            write!(
                f,
                "JSON nested deeper than {MAX_DEPTH} levels at byte {}",
                self.at
            )
        } else {
            write!(f, "invalid JSON at byte {}", self.at)
        }
    }
}

impl std::error::Error for DecodeError {}

/// The deepest nesting read (owner, 2026-12-11; Go's decoder allows 10000). Decoding,
/// printing, comparing and dropping an [`Arg`] all recurse, so this keeps them well
/// inside a 2 MiB stack (tokio's `spawn_blocking` threads).
const MAX_DEPTH: usize = 200;

/// Reads one JSON value the way Go's `json.Decoder` with `UseNumber` reads into `any`:
/// numbers keep their text, invalid UTF-8 and unpaired `\u` surrogates become U+FFFD,
/// and a repeated object key keeps its last value. Only white space may follow.
///
/// # Errors
///
/// [`DecodeError`] for anything that isn't exactly one JSON value.
pub fn decode(input: &[u8]) -> Result<Arg, DecodeError> {
    let mut d = Decoder { input, pos: 0 };
    let value = d.value(0)?;
    d.space();
    if d.pos != input.len() {
        return Err(d.error());
    }
    Ok(value)
}

/// Reads the first JSON value of `input` the way Go's `json.Decoder.Decode` does: what
/// follows the value is not looked at.
///
/// # Errors
///
/// [`DecodeError`] when `input` doesn't start with one JSON value.
pub fn decode_prefix(input: &[u8]) -> Result<Arg, DecodeError> {
    decode_first(input).map(|(value, _)| value)
}

/// [`decode_prefix`], with the number of bytes the value took (including the white
/// space before it), so the caller can look at what follows.
///
/// # Errors
///
/// [`DecodeError`] when `input` doesn't start with one JSON value.
pub fn decode_first(input: &[u8]) -> Result<(Arg, usize), DecodeError> {
    let mut d = Decoder { input, pos: 0 };
    let value = d.value(0)?;
    Ok((value, d.pos))
}

struct Decoder<'a> {
    input: &'a [u8],
    pos: usize,
}

impl Decoder<'_> {
    fn error(&self) -> DecodeError {
        DecodeError {
            at: self.pos,
            too_deep: false,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.input.get(self.pos).copied()
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn eat(&mut self, byte: u8) -> Result<(), DecodeError> {
        self.space();
        if self.peek() == Some(byte) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.error())
        }
    }

    fn value(&mut self, depth: usize) -> Result<Arg, DecodeError> {
        if depth >= MAX_DEPTH {
            return Err(DecodeError {
                at: self.pos,
                too_deep: true,
            });
        }
        self.space();
        match self.peek() {
            Some(b'{') => {
                self.pos += 1;
                let mut members = Args::new();
                self.space();
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    return Ok(Arg::Object(members));
                }
                loop {
                    self.space();
                    let key = self.string()?;
                    self.eat(b':')?;
                    let value = self.value(depth + 1)?;
                    members.insert(key, value);
                    self.space();
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b'}') => {
                            self.pos += 1;
                            return Ok(Arg::Object(members));
                        }
                        _ => return Err(self.error()),
                    }
                }
            }
            Some(b'[') => {
                self.pos += 1;
                let mut items = Vec::new();
                self.space();
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    return Ok(Arg::Array(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.space();
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b']') => {
                            self.pos += 1;
                            return Ok(Arg::Array(items));
                        }
                        _ => return Err(self.error()),
                    }
                }
            }
            Some(b'"') => Ok(Arg::String(self.string()?)),
            Some(b't') => self.word(b"true", Arg::Bool(true)),
            Some(b'f') => self.word(b"false", Arg::Bool(false)),
            Some(b'n') => self.word(b"null", Arg::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(self.error()),
        }
    }

    fn word(&mut self, word: &[u8], value: Arg) -> Result<Arg, DecodeError> {
        if self.input[self.pos..].starts_with(word) {
            self.pos += word.len();
            Ok(value)
        } else {
            Err(self.error())
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.pos;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        self.pos - start
    }

    fn number(&mut self) -> Result<Arg, DecodeError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return Err(self.error()),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if self.digits() == 0 {
                return Err(self.error());
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if self.digits() == 0 {
                return Err(self.error());
            }
        }
        let text = String::from_utf8_lossy(&self.input[start..self.pos]).into_owned();
        Ok(Arg::Number(text))
    }

    fn hex4(&self, at: usize) -> Option<u32> {
        let digits = self.input.get(at..at + 4)?;
        let text = std::str::from_utf8(digits).ok()?;
        if !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(text, 16).ok()
    }

    fn string(&mut self) -> Result<String, DecodeError> {
        if self.peek() != Some(b'"') {
            return Err(self.error());
        }
        self.pos += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(c) = self.peek() else {
                return Err(self.error());
            };
            match c {
                b'"' => {
                    self.pos += 1;
                    // Go replaces each invalid byte with U+FFFD.
                    return Ok(orchestra_platform::keys::text_from_bytes(&out));
                }
                b'\\' => self.escape(&mut out)?,
                0..=0x1f => return Err(self.error()),
                _ => {
                    out.push(c);
                    self.pos += 1;
                }
            }
        }
    }

    fn escape(&mut self, out: &mut Vec<u8>) -> Result<(), DecodeError> {
        let Some(&e) = self.input.get(self.pos + 1) else {
            return Err(self.error());
        };
        let simple = match e {
            b'"' => Some('"'),
            b'\\' => Some('\\'),
            b'/' => Some('/'),
            b'b' => Some('\u{8}'),
            b'f' => Some('\u{c}'),
            b'n' => Some('\n'),
            b'r' => Some('\r'),
            b't' => Some('\t'),
            b'u' => None,
            _ => return Err(self.error()),
        };
        if let Some(c) = simple {
            self.pos += 2;
            push_char(out, c);
            return Ok(());
        }
        let Some(first) = self.hex4(self.pos + 2) else {
            return Err(self.error());
        };
        self.pos += 6;
        let mut c = char::from_u32(first);
        if (0xD800..0xDC00).contains(&first)
            && self.input.get(self.pos) == Some(&b'\\')
            && self.input.get(self.pos + 1) == Some(&b'u')
            && let Some(second) = self.hex4(self.pos + 2)
        {
            if (0xDC00..0xE000).contains(&second) {
                c = char::from_u32(0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00));
                self.pos += 6;
            } else {
                // Go: the first is replaced, the second escape is read on its own.
                c = None;
            }
        }
        push_char(out, c.unwrap_or('\u{fffd}'));
        Ok(())
    }
}

fn push_char(out: &mut Vec<u8>, c: char) {
    let mut buf = [0u8; 4];
    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
}
