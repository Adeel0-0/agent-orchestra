//! Ignore patterns, as Go's watcher reads them (Go: `internal/watcher` `Translate` and
//! `normalize`).
//!
//! Go turns each Python `fnmatch` pattern into a Go regular expression and compiles it with
//! `regexp.MustCompile`. This module builds the same expression text ([`translate`]) and
//! then reads it with Go's own rules ([`Pattern::compile`]), for the part of Go's syntax
//! that `translate` can produce. Quirks are kept on purpose:
//!
//! - A byte outside a character class goes through `regexp.QuoteMeta(string(c))`, which
//!   turns each byte of a non-ASCII character into its own Latin-1 character, so `é.txt`
//!   matches `Ã©.txt` and never `é.txt`. Inside a class, the text is copied as it is.
//! - Go reads `[:alpha:]` and friends inside a class. Such a class then runs past the
//!   bracket `translate` meant to close it, so `[[:alpha:]]x` fails to compile, and
//!   `[[:alpha:]][ab]` matches a single character.
//! - Go panics on an expression it can't compile. Rust returns a [`PatternError`] with
//!   Go's text instead.

use std::fmt;

/// Go's `normalize`: backslashes become `/`, and on Windows the text is lowercased with
/// Go's `strings.ToLower` (Python's `os.path.normcase`).
pub fn normalize(s: &str) -> String {
    let s = s.replace('\\', "/");
    if cfg!(windows) { go_lower(&s) } else { s }
}

/// Go's `strings.ToLower`: each character's simple lowercase mapping (Unicode 17 in Go
/// 1.27.2). Rust's `to_lowercase` uses the full mapping, which differs only for `İ`
/// (U+0130): Go gives `i`, Rust `i` plus a combining dot.
pub fn go_lower(s: &str) -> String {
    s.chars().map(go_lower_char).collect()
}

/// Capital letters whose lowercase Rust 1.100 knows (a Unicode version after 17) but Go
/// 1.27.2 doesn't: Go keeps them as they are. Found by comparing every character.
const NEWER_THAN_GO: [u32; 20] = [
    0xA7DD, 0xA7E2, 0xAB6C, 0xAB6D, 0x1DF40, 0x1DF48, 0x1DF4A, 0x1DF4D, 0x1DF51, 0x1DF68, 0x1DF6A,
    0x1DF6C, 0x1DF6E, 0x1DF72, 0x1DF74, 0x1DF76, 0x1DF78, 0x1DF7A, 0x1DF7C, 0x1DF7E,
];

/// Go's `unicode.ToLower` for one character.
fn go_lower_char(c: char) -> char {
    if c == '\u{130}' {
        return 'i';
    }
    if NEWER_THAN_GO.contains(&u32::from(c)) {
        return c;
    }
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// Go's `Translate` before `regexp.MustCompile`: the text of the Go regular expression
/// for an `fnmatch` pattern, byte for byte.
pub fn translate(pat: &str) -> String {
    let b = pat.as_bytes();
    let mut out = String::from("^(?s:");
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b'*' => out.push_str(".*"),
            b'?' => out.push('.'),
            b'[' => {
                let mut j = i + 1;
                if j < b.len() && b[j] == b'!' {
                    j += 1;
                }
                if j < b.len() && b[j] == b']' {
                    j += 1;
                }
                while j < b.len() && b[j] != b']' {
                    j += 1;
                }
                if j >= b.len() {
                    out.push_str("\\[");
                    i += 1;
                    continue;
                }
                // Both ends are ASCII brackets, so this slice is whole characters.
                let class = pat.get(i + 1..j).unwrap_or_default().replace('\\', "\\\\");
                out.push('[');
                if let Some(rest) = class.strip_prefix('!') {
                    out.push('^');
                    out.push_str(rest);
                } else {
                    if class.starts_with('^') {
                        out.push('\\');
                    }
                    out.push_str(&class);
                }
                out.push(']');
                i = j;
            }
            _ => quote_meta_byte(&mut out, c),
        }
        i += 1;
    }
    out.push_str(")$");
    out
}

/// Go's `regexp.QuoteMeta(string(c))` for one byte `c`: `string(c)` makes the character
/// U+00XX, so a byte of a multi-byte character becomes a Latin-1 character.
fn quote_meta_byte(out: &mut String, c: u8) {
    if br"\.+*?()|[]{}^$".contains(&c) {
        out.push('\\');
    }
    out.push(char::from(c));
}

/// What went wrong compiling a translated pattern. The first group are Go's own
/// `regexp/syntax` error codes, with Go's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatternErrorKind {
    /// Go's `ErrMissingBracket`.
    MissingBracket,
    /// Go's `ErrInvalidCharRange`.
    InvalidCharRange,
    /// Go's `ErrMissingParen`.
    MissingParen,
    /// Go's `ErrUnexpectedParen`.
    UnexpectedParen,
    /// Go's `ErrMissingRepeatArgument`.
    MissingRepeatArgument,
    /// Go's `ErrInvalidRepeatOp`.
    InvalidRepeatOp,
    /// Syntax Go may accept but this port doesn't read: `(`, `|`, `{`, a repeated group or
    /// an escape such as `\d`. `translate` only produces these when a `[:name:]` class
    /// runs past its bracket into the text of a later class.
    Unsupported,
}

impl PatternErrorKind {
    fn text(self) -> &'static str {
        match self {
            Self::MissingBracket => "missing closing ]",
            Self::InvalidCharRange => "invalid character class range",
            Self::MissingParen => "missing closing )",
            Self::UnexpectedParen => "unexpected )",
            Self::MissingRepeatArgument => "missing argument to repetition operator",
            Self::InvalidRepeatOp => "invalid nested repetition operator",
            Self::Unsupported => "syntax not supported by the Rust port",
        }
    }
}

/// An ignore pattern whose Go expression doesn't compile. Go panics here
/// (`regexp.MustCompile`); the text is Go's panic message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternError {
    /// The translated expression.
    pub regexp: String,
    /// Which error.
    pub kind: PatternErrorKind,
    /// The part of the expression Go names.
    pub expr: String,
}

impl fmt::Display for PatternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "regexp: Compile(`{}`): error parsing regexp: {}: `{}`",
            self.regexp,
            self.kind.text(),
            self.expr
        )
    }
}

impl std::error::Error for PatternError {}

/// One thing the expression matches.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Atom {
    /// One character.
    Lit(char),
    /// `.`: any character; `\n` only with the `s` flag.
    Any { newline: bool },
    /// A character class: sorted, merged ranges, already negated if it was `[^...]`.
    Class(Vec<(u32, u32)>),
    /// `^` (Go's `OpBeginText`, as `m` is off).
    Begin,
    /// `$` (Go's `OpEndText`).
    End,
}

/// How often an atom repeats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Repeat {
    One,
    Star,
    Plus,
    Quest,
}

/// A compiled ignore pattern: Go's `*regexp.Regexp` for what `translate` produces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    nodes: Vec<(Atom, Repeat)>,
}

/// The highest Unicode scalar value.
const MAX_RUNE: u32 = 0x10_FFFF;

impl Pattern {
    /// Go's `regexp.MustCompile(translated)`, for the syntax `translate` produces.
    pub fn compile(re: &str) -> Result<Self, PatternError> {
        Parser { re, pos: 0 }.parse()
    }

    /// Go's `MatchString`: whether the expression matches somewhere in `s`.
    pub fn is_match(&self, s: &str) -> bool {
        let text: Vec<char> = s.chars().collect();
        let n = text.len();
        // Every start position, as Go searches without an implied anchor.
        let mut set = vec![true; n + 1];
        for (atom, repeat) in &self.nodes {
            set = match repeat {
                Repeat::One => step(atom, &text, &set),
                Repeat::Quest => union(&set, &step(atom, &text, &set)),
                Repeat::Star => closure(atom, &text, set),
                Repeat::Plus => {
                    let once = step(atom, &text, &set);
                    closure(atom, &text, once)
                }
            };
            if !set.contains(&true) {
                return false;
            }
        }
        true
    }
}

/// The positions reached from `set` by matching `atom` once.
fn step(atom: &Atom, text: &[char], set: &[bool]) -> Vec<bool> {
    let n = text.len();
    let mut next = vec![false; n + 1];
    for (pos, _) in set.iter().enumerate().filter(|(_, on)| **on) {
        match atom {
            Atom::Begin if pos == 0 => next[pos] = true,
            Atom::End if pos == n => next[pos] = true,
            Atom::Begin | Atom::End => {}
            _ => {
                if let Some(&c) = text.get(pos)
                    && consumes(atom, c)
                {
                    next[pos + 1] = true;
                }
            }
        }
    }
    next
}

/// Whether a character-consuming atom matches `c`.
fn consumes(atom: &Atom, c: char) -> bool {
    match atom {
        Atom::Lit(l) => *l == c,
        Atom::Any { newline } => *newline || c != '\n',
        Atom::Class(ranges) => {
            let c = u32::from(c);
            ranges.iter().any(|&(lo, hi)| lo <= c && c <= hi)
        }
        Atom::Begin | Atom::End => false,
    }
}

fn union(a: &[bool], b: &[bool]) -> Vec<bool> {
    a.iter().zip(b).map(|(x, y)| *x || *y).collect()
}

/// `atom*` from `set`: every position reachable by zero or more matches. A zero-width
/// atom adds nothing; a consuming one only moves forward, so one sweep is enough.
fn closure(atom: &Atom, text: &[char], mut set: Vec<bool>) -> Vec<bool> {
    if matches!(atom, Atom::Begin | Atom::End) {
        return set;
    }
    for (pos, &c) in text.iter().enumerate() {
        if set[pos] && consumes(atom, c) {
            set[pos + 1] = true;
        }
    }
    set
}

/// Reads a translated expression with Go's `regexp/syntax` rules (Perl flags, as
/// `regexp.Compile` uses), for the subset `translate` can produce.
struct Parser<'a> {
    re: &'a str,
    pos: usize,
}

/// The fixed start `translate` writes: begin of text, then a group with the `s` flag.
const PREFIX: &str = "^(?s:";

impl Parser<'_> {
    fn error(&self, kind: PatternErrorKind, expr: &str) -> PatternError {
        PatternError {
            regexp: self.re.to_owned(),
            kind,
            expr: expr.to_owned(),
        }
    }

    fn rest(&self) -> &str {
        self.re.get(self.pos..).unwrap_or_default()
    }

    fn parse(mut self) -> Result<Pattern, PatternError> {
        if !self.re.starts_with(PREFIX) {
            return Err(self.error(PatternErrorKind::Unsupported, self.re));
        }
        self.pos = PREFIX.len();
        let mut nodes = vec![(Atom::Begin, Repeat::One)];
        let mut depth = 1usize;
        // Whether the last node can take a repetition, and where its repetition operator
        // starts if it already has one (Go's `lastRepeat`).
        let mut last_repeatable = false;
        let mut last_repeat: Option<usize> = None;
        while let Some(c) = self.rest().chars().next() {
            let start = self.pos;
            self.pos += c.len_utf8();
            let atom = match c {
                '*' | '+' | '?' => {
                    // Go reads `*?`, `+?` and `??` as non-greedy: the same matches.
                    if self.rest().starts_with('?') {
                        self.pos += 1;
                    }
                    if let Some(prev) = last_repeat {
                        let expr = self.re.get(prev..self.pos).unwrap_or_default();
                        return Err(self.error(PatternErrorKind::InvalidRepeatOp, expr));
                    }
                    if !last_repeatable {
                        let expr = self.re.get(start..self.pos).unwrap_or_default();
                        return Err(self.error(PatternErrorKind::MissingRepeatArgument, expr));
                    }
                    if let Some(last) = nodes.last_mut() {
                        last.1 = match c {
                            '*' => Repeat::Star,
                            '+' => Repeat::Plus,
                            _ => Repeat::Quest,
                        };
                    }
                    last_repeat = Some(start);
                    continue;
                }
                ')' => {
                    if depth == 0 {
                        return Err(self.error(PatternErrorKind::UnexpectedParen, self.re));
                    }
                    depth -= 1;
                    // Go would repeat the whole group; this port doesn't read that.
                    if matches!(self.rest().chars().next(), Some('*' | '+' | '?')) {
                        return Err(self.error(PatternErrorKind::Unsupported, self.re));
                    }
                    last_repeatable = false;
                    last_repeat = None;
                    continue;
                }
                '(' | '|' | '{' => return Err(self.error(PatternErrorKind::Unsupported, self.re)),
                '^' => Atom::Begin,
                '$' => Atom::End,
                '.' => Atom::Any { newline: depth > 0 },
                '[' => self.class(start)?,
                '\\' => {
                    let Some(e) = self.rest().chars().next() else {
                        return Err(self.error(PatternErrorKind::Unsupported, self.re));
                    };
                    if !e.is_ascii() || e.is_ascii_alphanumeric() {
                        return Err(self.error(PatternErrorKind::Unsupported, self.re));
                    }
                    self.pos += 1;
                    Atom::Lit(e)
                }
                other => Atom::Lit(other),
            };
            nodes.push((atom, Repeat::One));
            last_repeatable = true;
            last_repeat = None;
        }
        if depth > 0 {
            return Err(self.error(PatternErrorKind::MissingParen, self.re));
        }
        Ok(Pattern { nodes })
    }

    /// Go's `parseClass`. `start` is the position of `[`; the class may run past the
    /// bracket `translate` meant to close it.
    fn class(&mut self, start: usize) -> Result<Atom, PatternError> {
        let whole = self.re.get(start..).unwrap_or_default().to_owned();
        let mut negate = false;
        if self.rest().starts_with('^') {
            negate = true;
            self.pos += 1;
        }
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        let mut first = true;
        loop {
            let t = self.rest();
            if t.starts_with(']') && !first {
                self.pos += 1;
                break;
            }
            first = false;
            if t.len() > 2
                && t.starts_with("[:")
                && let Some(group) = self.named_class()?
            {
                ranges.extend_from_slice(group);
                continue;
            }
            let item_start = self.pos;
            let lo = self.class_char(&whole)?;
            let mut hi = lo;
            let t = self.rest();
            if t.len() >= 2 && t.starts_with('-') && !t[1..].starts_with(']') {
                self.pos += 1;
                hi = self.class_char(&whole)?;
                if hi < lo {
                    let expr = self.re.get(item_start..self.pos).unwrap_or_default();
                    return Err(self.error(PatternErrorKind::InvalidCharRange, expr));
                }
            }
            ranges.push((lo, hi));
        }
        let ranges = merge(ranges);
        Ok(Atom::Class(if negate {
            negate_ranges(&ranges)
        } else {
            ranges
        }))
    }

    /// Go's `parseClassChar`: one character, or an escaped one.
    fn class_char(&mut self, whole: &str) -> Result<u32, PatternError> {
        let Some(c) = self.rest().chars().next() else {
            return Err(self.error(PatternErrorKind::MissingBracket, whole));
        };
        self.pos += c.len_utf8();
        if c != '\\' {
            return Ok(u32::from(c));
        }
        match self.rest().chars().next() {
            Some(e) if e.is_ascii() && !e.is_ascii_alphanumeric() => {
                self.pos += 1;
                Ok(u32::from(e))
            }
            _ => Err(self.error(PatternErrorKind::Unsupported, self.re)),
        }
    }

    /// Go's `parseNamedClass`: `[:name:]`, where Go looks for `:]` anywhere in the rest of
    /// the expression, even past the class.
    fn named_class(&mut self) -> Result<Option<&'static [(u32, u32)]>, PatternError> {
        let t = self.rest();
        let Some(end) = t.get(2..).and_then(|s| s.find(":]")) else {
            return Ok(None);
        };
        let name = t.get(..end + 4).unwrap_or_default();
        match posix_group(name) {
            Some(group) => {
                self.pos += name.len();
                Ok(Some(group))
            }
            None => Err(self.error(PatternErrorKind::InvalidCharRange, name)),
        }
    }
}

/// Go's `posixGroup` table (`regexp/syntax/perl_groups.go`), negated forms included.
fn posix_group(name: &str) -> Option<&'static [(u32, u32)]> {
    const ALNUM: &[(u32, u32)] = &[(0x30, 0x39), (0x41, 0x5a), (0x61, 0x7a)];
    const ALPHA: &[(u32, u32)] = &[(0x41, 0x5a), (0x61, 0x7a)];
    const ASCII: &[(u32, u32)] = &[(0x00, 0x7f)];
    const BLANK: &[(u32, u32)] = &[(0x09, 0x09), (0x20, 0x20)];
    const CNTRL: &[(u32, u32)] = &[(0x00, 0x1f), (0x7f, 0x7f)];
    const DIGIT: &[(u32, u32)] = &[(0x30, 0x39)];
    const GRAPH: &[(u32, u32)] = &[(0x21, 0x7e)];
    const LOWER: &[(u32, u32)] = &[(0x61, 0x7a)];
    const PRINT: &[(u32, u32)] = &[(0x20, 0x7e)];
    const PUNCT: &[(u32, u32)] = &[(0x21, 0x2f), (0x3a, 0x40), (0x5b, 0x60), (0x7b, 0x7e)];
    const SPACE: &[(u32, u32)] = &[(0x09, 0x0d), (0x20, 0x20)];
    const UPPER: &[(u32, u32)] = &[(0x41, 0x5a)];
    const WORD: &[(u32, u32)] = &[(0x30, 0x39), (0x41, 0x5a), (0x5f, 0x5f), (0x61, 0x7a)];
    const XDIGIT: &[(u32, u32)] = &[(0x30, 0x39), (0x41, 0x46), (0x61, 0x66)];
    const NOT_ALNUM: &[(u32, u32)] = &[(0, 0x2f), (0x3a, 0x40), (0x5b, 0x60), (0x7b, MAX_RUNE)];
    const NOT_ALPHA: &[(u32, u32)] = &[(0, 0x40), (0x5b, 0x60), (0x7b, MAX_RUNE)];
    const NOT_ASCII: &[(u32, u32)] = &[(0x80, MAX_RUNE)];
    const NOT_BLANK: &[(u32, u32)] = &[(0, 0x08), (0x0a, 0x1f), (0x21, MAX_RUNE)];
    const NOT_CNTRL: &[(u32, u32)] = &[(0x20, 0x7e), (0x80, MAX_RUNE)];
    const NOT_DIGIT: &[(u32, u32)] = &[(0, 0x2f), (0x3a, MAX_RUNE)];
    const NOT_GRAPH: &[(u32, u32)] = &[(0, 0x20), (0x7f, MAX_RUNE)];
    const NOT_LOWER: &[(u32, u32)] = &[(0, 0x60), (0x7b, MAX_RUNE)];
    const NOT_PRINT: &[(u32, u32)] = &[(0, 0x1f), (0x7f, MAX_RUNE)];
    const NOT_PUNCT: &[(u32, u32)] = &[
        (0, 0x20),
        (0x30, 0x39),
        (0x41, 0x5a),
        (0x61, 0x7a),
        (0x7f, MAX_RUNE),
    ];
    const NOT_SPACE: &[(u32, u32)] = &[(0, 0x08), (0x0e, 0x1f), (0x21, MAX_RUNE)];
    const NOT_UPPER: &[(u32, u32)] = &[(0, 0x40), (0x5b, MAX_RUNE)];
    const NOT_WORD: &[(u32, u32)] = &[
        (0, 0x2f),
        (0x3a, 0x40),
        (0x5b, 0x5e),
        (0x60, 0x60),
        (0x7b, MAX_RUNE),
    ];
    const NOT_XDIGIT: &[(u32, u32)] = &[(0, 0x2f), (0x3a, 0x40), (0x47, 0x60), (0x67, MAX_RUNE)];
    Some(match name {
        "[:alnum:]" => ALNUM,
        "[:alpha:]" => ALPHA,
        "[:ascii:]" => ASCII,
        "[:blank:]" => BLANK,
        "[:cntrl:]" => CNTRL,
        "[:digit:]" => DIGIT,
        "[:graph:]" => GRAPH,
        "[:lower:]" => LOWER,
        "[:print:]" => PRINT,
        "[:punct:]" => PUNCT,
        "[:space:]" => SPACE,
        "[:upper:]" => UPPER,
        "[:word:]" => WORD,
        "[:xdigit:]" => XDIGIT,
        "[:^alnum:]" => NOT_ALNUM,
        "[:^alpha:]" => NOT_ALPHA,
        "[:^ascii:]" => NOT_ASCII,
        "[:^blank:]" => NOT_BLANK,
        "[:^cntrl:]" => NOT_CNTRL,
        "[:^digit:]" => NOT_DIGIT,
        "[:^graph:]" => NOT_GRAPH,
        "[:^lower:]" => NOT_LOWER,
        "[:^print:]" => NOT_PRINT,
        "[:^punct:]" => NOT_PUNCT,
        "[:^space:]" => NOT_SPACE,
        "[:^upper:]" => NOT_UPPER,
        "[:^word:]" => NOT_WORD,
        "[:^xdigit:]" => NOT_XDIGIT,
        _ => return None,
    })
}

/// Sorts and merges overlapping or touching ranges.
fn merge(mut ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    ranges.sort_unstable();
    let mut out: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
    for (lo, hi) in ranges {
        match out.last_mut() {
            Some(last) if lo <= last.1.saturating_add(1) => last.1 = last.1.max(hi),
            _ => out.push((lo, hi)),
        }
    }
    out
}

/// Go's `negateClass` over sorted, merged ranges (Perl flags: `\n` isn't special).
fn negate_ranges(ranges: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut next = 0u32;
    for &(lo, hi) in ranges {
        if lo > next {
            out.push((next, lo - 1));
        }
        next = hi.saturating_add(1);
    }
    if next <= MAX_RUNE {
        out.push((next, MAX_RUNE));
    }
    out
}

#[cfg(test)]
#[path = "fnmatch_tests.rs"]
mod tests;
