//! The parts of Go's `encoding/json` that `config.Load` depends on, with Go's error texts.
//!
//! Go 1.27's `encoding/json` is built on `encoding/json/v2` (`goexperiment.jsonv2`), so
//! its messages are v2's, translated by `transformSyntacticError` and
//! `UnmarshalTypeError.Error` (`src/encoding/json/v2_scanner.go`, `v2_decode.go`,
//! `v2_inject.go`, `internal/jsonwire` and `jsontext`). This module copies them:
//!
//! - [`check_syntax`] is `checkValid`: the first syntax error, as text.
//! - [`check_numbers`] is the first read into `any`: a number too large for `float64`.
//! - [`Lexer`] reads the tokens of text that passed [`check_syntax`].
//!
//! All of it works without recursion, so text nested 10000 deep can't overflow the stack.

use orchestra_platform::go_quote;

use crate::gojson;

/// Go's `maxNestingDepth` in `jsontext`.
const MAX_DEPTH: usize = 10_000;

/// Go's `errUnexpectedEnd`.
const UNEXPECTED_END: &str = "unexpected end of JSON input";

/// Checks the syntax as Go's `checkValid` does, and returns Go's message for the first
/// error, such as `invalid character '}' looking for beginning of object key string`.
pub(crate) fn check_syntax(input: &[u8]) -> Result<(), String> {
    Scanner { b: input, pos: 0 }.run()
}

struct Scanner<'a> {
    b: &'a [u8],
    pos: usize,
}

impl Scanner<'_> {
    fn eof(&self) -> bool {
        self.pos >= self.b.len()
    }

    /// Go's `ConsumeWhitespace`.
    fn space(&mut self) {
        while let Some(b' ' | b'\t' | b'\r' | b'\n') = self.b.get(self.pos) {
            self.pos += 1;
        }
    }

    /// `invalid character 'x' <where>` for the character at `at`.
    fn invalid(&self, at: usize, place: &str) -> String {
        format!(
            "invalid character {} {place}",
            quote_first_rune(&self.b[at..])
        )
    }

    /// Skips space, and fails at the end of the input.
    fn space_then_more(&mut self) -> Result<(), String> {
        self.space();
        if self.eof() {
            Err(UNEXPECTED_END.to_owned())
        } else {
            Ok(())
        }
    }

    fn run(mut self) -> Result<(), String> {
        let mut stack: Vec<u8> = Vec::new();
        'value: loop {
            self.space_then_more()?;
            match self.b[self.pos] {
                open @ (b'{' | b'[') => {
                    if stack.len() == MAX_DEPTH {
                        return Err("exceeded max depth".to_owned());
                    }
                    self.pos += 1;
                    self.space_then_more()?;
                    let close = if open == b'{' { b'}' } else { b']' };
                    if self.b[self.pos] == close {
                        self.pos += 1;
                    } else {
                        stack.push(open);
                        if open == b'{' {
                            self.key()?;
                        }
                        continue 'value;
                    }
                }
                b'"' => self.string()?,
                b't' => self.literal("true")?,
                b'f' => self.literal("false")?,
                b'n' => self.literal("null")?,
                b'-' | b'0'..=b'9' => self.number()?,
                _ => return Err(self.invalid(self.pos, "looking for beginning of value")),
            }
            // The value is complete: close the containers that end here.
            loop {
                self.space();
                let Some(&open) = stack.last() else {
                    if self.eof() {
                        return Ok(());
                    }
                    return Err(self.invalid(self.pos, "after top-level value"));
                };
                if self.eof() {
                    return Err(UNEXPECTED_END.to_owned());
                }
                let (close, place) = if open == b'{' {
                    (b'}', "after object key:value pair")
                } else {
                    (b']', "after array element")
                };
                match self.b[self.pos] {
                    b',' => {
                        self.pos += 1;
                        if open == b'{' {
                            self.key()?;
                        }
                        continue 'value;
                    }
                    c if c == close => {
                        self.pos += 1;
                        stack.pop();
                    }
                    _ => return Err(self.invalid(self.pos, place)),
                }
            }
        }
    }

    /// An object member's name and its colon.
    fn key(&mut self) -> Result<(), String> {
        self.space_then_more()?;
        if self.b[self.pos] != b'"' {
            return Err(self.invalid(self.pos, "looking for beginning of object key string"));
        }
        self.string()?;
        self.space_then_more()?;
        if self.b[self.pos] != b':' {
            return Err(self.invalid(self.pos, "after object key"));
        }
        self.pos += 1;
        Ok(())
    }

    /// Go's `ConsumeLiteral`.
    fn literal(&mut self, word: &str) -> Result<(), String> {
        for (i, expected) in word.bytes().enumerate() {
            let Some(&c) = self.b.get(self.pos + i) else {
                return Err(UNEXPECTED_END.to_owned());
            };
            if c != expected {
                let place = format!(
                    "in literal {word} (expecting {})",
                    quote_rune(char::from(expected))
                );
                return Err(self.invalid(self.pos + i, &place));
            }
        }
        self.pos += word.len();
        Ok(())
    }

    fn digits(&mut self) {
        while let Some(b'0'..=b'9') = self.b.get(self.pos) {
            self.pos += 1;
        }
    }

    /// One required digit, then any more.
    fn required_digits(&mut self) -> Result<(), String> {
        match self.b.get(self.pos) {
            None => Err(UNEXPECTED_END.to_owned()),
            Some(b'0'..=b'9') => {
                self.digits();
                Ok(())
            }
            Some(_) => Err(self.invalid(self.pos, "in numeric literal")),
        }
    }

    /// Go's `ConsumeNumber`.
    fn number(&mut self) -> Result<(), String> {
        if self.b[self.pos] == b'-' {
            self.pos += 1;
        }
        match self.b.get(self.pos) {
            None => return Err(UNEXPECTED_END.to_owned()),
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => self.digits(),
            Some(_) => return Err(self.invalid(self.pos, "in numeric literal")),
        }
        if self.b.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            self.required_digits()?;
        }
        if let Some(b'e' | b'E') = self.b.get(self.pos) {
            self.pos += 1;
            if let Some(b'+' | b'-') = self.b.get(self.pos) {
                self.pos += 1;
            }
            self.required_digits()?;
        }
        Ok(())
    }

    /// Go's `ConsumeString` with invalid UTF-8 allowed, as `checkValid` does it.
    fn string(&mut self) -> Result<(), String> {
        self.pos += 1;
        loop {
            let Some(&c) = self.b.get(self.pos) else {
                return Err(UNEXPECTED_END.to_owned());
            };
            match c {
                b'"' => {
                    self.pos += 1;
                    return Ok(());
                }
                b'\\' => self.escape()?,
                0..=0x1f => return Err(self.invalid(self.pos, "in string")),
                0x20..=0x7f => self.pos += 1,
                _ => match decode_rune(&self.b[self.pos..]) {
                    Some((_, width)) => self.pos += width,
                    None if !full_rune(&self.b[self.pos..]) => {
                        return Err(UNEXPECTED_END.to_owned());
                    }
                    None => self.pos += 1,
                },
            }
        }
    }

    fn escape(&mut self) -> Result<(), String> {
        let rest = &self.b[self.pos..];
        let Some(&kind) = rest.get(1) else {
            return Err(UNEXPECTED_END.to_owned());
        };
        match kind {
            b'/' | b'"' | b'\\' | b'b' | b'f' | b'n' | b'r' | b't' => self.pos += 2,
            b'u' => {
                if rest.len() < 6 {
                    if has_escaped_utf16_prefix(rest) {
                        return Err(UNEXPECTED_END.to_owned());
                    }
                    return Err(invalid_escape(rest));
                }
                if !rest[2..6].iter().all(u8::is_ascii_hexdigit) {
                    return Err(invalid_escape(&rest[..6]));
                }
                self.pos += 6;
            }
            _ => return Err(invalid_escape(&rest[..2])),
        }
        Ok(())
    }
}

/// Go's `hasEscapedUTF16Prefix` for a first half: `\u` and up to four hex digits.
fn has_escaped_utf16_prefix(b: &[u8]) -> bool {
    b.iter().enumerate().all(|(i, &c)| match i {
        0 => c == b'\\',
        1 => c == b'u',
        2..=5 => c.is_ascii_hexdigit(),
        _ => true,
    })
}

/// One UTF-8 character of two to four bytes at the start of `b`, as Go's
/// `utf8.DecodeRune` accepts it, with its width.
fn decode_rune(b: &[u8]) -> Option<(char, usize)> {
    let width = match b.first()? {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return None,
    };
    let text = std::str::from_utf8(b.get(..width)?).ok()?;
    text.chars().next().map(|c| (c, width))
}

/// Go's `utf8.FullRune`: whether `b` starts with a whole character or with bytes that can
/// never become one. `false` means the input stopped in the middle of a character.
fn full_rune(b: &[u8]) -> bool {
    let Some(&first) = b.first() else {
        return false;
    };
    let width = match first {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return true,
    };
    if b.len() >= width {
        return true;
    }
    let (lo, hi) = match first {
        0xE0 => (0xA0, 0xBF),
        0xED => (0x80, 0x9F),
        0xF0 => (0x90, 0xBF),
        0xF4 => (0x80, 0x8F),
        _ => (0x80, 0xBF),
    };
    if b.len() > 1 && !(lo..=hi).contains(&b[1]) {
        return true;
    }
    b.len() > 2 && !(0x80..=0xBF).contains(&b[2])
}

/// The bytes split into characters, with each byte that isn't valid UTF-8 on its own.
fn runes(b: &[u8]) -> Vec<Result<char, u8>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] < 0x80 {
            out.push(Ok(char::from(b[i])));
            i += 1;
        } else if let Some((c, width)) = decode_rune(&b[i..]) {
            out.push(Ok(c));
            i += width;
        } else {
            out.push(Err(b[i]));
            i += 1;
        }
    }
    out
}

/// Go's `strconv.QuoteRune`: `'x'`, with Go's escapes.
fn quote_rune(c: char) -> String {
    match c {
        '\'' => r"'\''".to_owned(),
        '"' => "'\"'".to_owned(),
        _ => format!("'{}'", quote_inner(c)),
    }
}

/// What `go_quote` writes for `c`, without the quotes.
fn quote_inner(c: char) -> String {
    let quoted = go_quote(c.encode_utf8(&mut [0; 4]));
    quoted[1..quoted.len() - 1].to_owned()
}

/// Go's `jsonwire.QuoteRune`: the first character, or `'\xff'` for a bad byte.
fn quote_first_rune(b: &[u8]) -> String {
    match runes(b).first() {
        Some(Ok(c)) => quote_rune(*c),
        Some(Err(byte)) => format!(r"'\x{byte:x}'"),
        None => "''".to_owned(),
    }
}

/// Go's `invalid escape sequence <what> in string` (`InvalidTextError.Error`).
fn invalid_escape(what: &[u8]) -> String {
    let chars = runes(what);
    let quoted = if chars.len() == 1 {
        quote_first_rune(what)
    } else if chars.iter().any(|c| needs_escape(*c)) {
        // Go's `strconv.Quote`, with bad bytes as `\xff`.
        let mut out = String::from("\"");
        for c in &chars {
            match c {
                Ok(c) => out.push_str(&quote_inner(*c)),
                Err(byte) => out.push_str(&format!(r"\x{byte:02x}")),
            }
        }
        out.push('"');
        out
    } else {
        let text: String = chars.iter().filter_map(|c| c.ok()).collect();
        format!("`{text}`")
    };
    format!("invalid escape sequence {quoted} in string")
}

/// Whether Go writes the text with `strconv.Quote` instead of backquotes: a backquote,
/// U+FFFD or a bad byte, whitespace, or a character Go doesn't print as it is.
fn needs_escape(c: Result<char, u8>) -> bool {
    match c {
        Err(_) => true,
        Ok(c) => {
            c == '`'
                || c == char::REPLACEMENT_CHARACTER
                || c.is_whitespace()
                || (c != '"' && c != '\\' && quote_inner(c).chars().count() != 1)
        }
    }
}

/// A token of text that passed [`check_syntax`].
#[derive(Debug, PartialEq)]
pub(super) enum Token<'a> {
    /// `{`.
    ObjectStart,
    /// `[`.
    ArrayStart,
    /// `}` or `]`.
    End,
    /// A string, decoded as Go decodes it (U+FFFD for bad bytes and lone surrogates).
    String(String),
    /// A number's text.
    Number(&'a str),
    /// `true` or `false`.
    Bool(bool),
    /// `null`.
    Null,
}

impl Token<'_> {
    /// The word Go's `UnmarshalTypeError` uses for this kind of value.
    pub(super) fn kind(&self) -> &'static str {
        match self {
            Token::ObjectStart | Token::End => "object",
            Token::ArrayStart => "array",
            Token::String(_) => "string",
            Token::Number(_) => "number",
            Token::Bool(_) => "bool",
            Token::Null => "null",
        }
    }
}

/// Reads the tokens of text that passed [`check_syntax`], skipping space, `,` and `:`.
pub(super) struct Lexer<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Lexer<'a> {
    pub(super) fn new(input: &'a [u8]) -> Self {
        Self { b: input, pos: 0 }
    }

    /// The next token, or `None` at the end.
    pub(super) fn next_token(&mut self) -> Option<Token<'a>> {
        while let Some(b' ' | b'\t' | b'\r' | b'\n' | b',' | b':') = self.b.get(self.pos) {
            self.pos += 1;
        }
        let start = self.pos;
        let token = match *self.b.get(start)? {
            b'{' => Token::ObjectStart,
            b'[' => Token::ArrayStart,
            b'}' | b']' => Token::End,
            b'"' => {
                let mut end = start + 1;
                while let Some(&c) = self.b.get(end) {
                    match c {
                        b'\\' => end += 2,
                        b'"' => break,
                        _ => end += 1,
                    }
                }
                let end = (end + 1).min(self.b.len());
                self.pos = end;
                // The syntax was checked, so this reads; anything else gives "".
                return Some(match gojson::decode(&self.b[start..end]) {
                    Ok(gojson::Value::String(ref text)) => Token::String(text.clone()),
                    _ => Token::String(String::new()),
                });
            }
            b't' => {
                self.pos += 3;
                Token::Bool(true)
            }
            b'f' => {
                self.pos += 4;
                Token::Bool(false)
            }
            b'n' => {
                self.pos += 3;
                Token::Null
            }
            _ => {
                let mut end = start;
                while let Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') = self.b.get(end) {
                    end += 1;
                }
                self.pos = end;
                return Some(Token::Number(
                    std::str::from_utf8(&self.b[start..end]).unwrap_or("0"),
                ));
            }
        };
        self.pos += 1;
        Some(token)
    }

    /// Skips the rest of a value whose first token was `first`.
    pub(super) fn skip_rest(&mut self, first: &Token<'_>) {
        if !matches!(first, Token::ObjectStart | Token::ArrayStart) {
            return;
        }
        let mut depth = 1_usize;
        while depth > 0 {
            match self.next_token() {
                Some(Token::ObjectStart | Token::ArrayStart) => depth += 1,
                Some(Token::End) => depth -= 1,
                Some(_) => {}
                None => return,
            }
        }
    }
}

/// Go's `UnmarshalTypeError.Error` (Go 1.27): `value` is the kind of JSON value,
/// `root` the Go type's name ("" for `any`), `path` the JSON Pointer's tokens and `ty`
/// the Go type.
pub(super) fn type_error(value: &str, root: &str, path: &[String], ty: &str) -> String {
    // Go turns the JSON Pointer into a field path: `/a~1b/0` becomes `a~1b.0`.
    let field = path
        .iter()
        .map(|token| token.replace('~', "~0").replace('/', "~1"))
        .collect::<Vec<_>>()
        .join(".");
    if root.is_empty() && field.is_empty() {
        return format!("json: cannot unmarshal {value} into Go value of type {ty}");
    }
    // As a heuristic, Go leaves out "Go struct field " when the last part is an index.
    let last = field.rsplit('.').next().unwrap_or_default();
    let into = if !last.is_empty() && last.bytes().all(|c| c.is_ascii_digit()) {
        ""
    } else {
        "Go struct field "
    };
    format!("json: cannot unmarshal {value} into {into}{root}.{field} of type {ty}")
}

/// One open array or object while checking numbers.
enum Frame {
    /// The index of the element being read.
    Array(usize),
    /// The name of the member being read, or `None` before its name.
    Object(Option<String>),
}

/// Go's first read, into `any`: every number must fit in a `float64`. Returns Go's
/// message for the first that doesn't, such as `json: cannot unmarshal number 1e400 into
/// Go struct field .a of type float64`.
pub(crate) fn check_numbers(input: &[u8]) -> Result<(), String> {
    let mut lexer = Lexer::new(input);
    let mut stack: Vec<Frame> = Vec::new();
    while let Some(token) = lexer.next_token() {
        if let Some(Frame::Object(name @ None)) = stack.last_mut() {
            match token {
                Token::String(text) => *name = Some(text),
                _ => {
                    // `}`: the object is complete.
                    stack.pop();
                    value_done(&mut stack);
                }
            }
            continue;
        }
        match token {
            Token::ObjectStart => stack.push(Frame::Object(None)),
            Token::ArrayStart => stack.push(Frame::Array(0)),
            Token::End => {
                stack.pop();
                value_done(&mut stack);
            }
            Token::Number(text) => {
                if !text.parse::<f64>().is_ok_and(f64::is_finite) {
                    let path: Vec<String> = stack
                        .iter()
                        .map(|frame| match frame {
                            Frame::Array(i) => i.to_string(),
                            Frame::Object(name) => name.clone().unwrap_or_default(),
                        })
                        .collect();
                    return Err(type_error(&format!("number {text}"), "", &path, "float64"));
                }
                value_done(&mut stack);
            }
            Token::String(_) | Token::Bool(_) | Token::Null => value_done(&mut stack),
        }
    }
    Ok(())
}

/// Moves the innermost array or object past the value just read.
fn value_done(stack: &mut [Frame]) {
    match stack.last_mut() {
        Some(Frame::Array(i)) => *i += 1,
        Some(Frame::Object(name)) => *name = None,
        None => {}
    }
}
