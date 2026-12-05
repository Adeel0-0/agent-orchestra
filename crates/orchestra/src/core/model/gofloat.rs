//! Go's `strconv.ParseFloat(text, 64)`, read the way Go reads it: the same accepted
//! spellings, the same errors and the same rounding.

use std::fmt;

use orchestra_platform::go_quote;

/// A text that Go's `strconv.ParseFloat` refuses. The field is the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseFloatError {
    /// `invalid syntax`.
    Syntax(String),
    /// `value out of range`: the number is too large for an `f64`.
    Range(String),
}

impl fmt::Display for ParseFloatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (text, reason) = match self {
            Self::Syntax(text) => (text, "invalid syntax"),
            Self::Range(text) => (text, "value out of range"),
        };
        write!(
            f,
            "strconv.ParseFloat: parsing {}: {reason}",
            go_quote(text)
        )
    }
}

impl std::error::Error for ParseFloatError {}

/// Go's `strconv.ParseFloat(text, 64)`. Beyond what Rust's `str::parse` accepts, it reads
/// `_` between digits, hexadecimal floats (`0x1p-2`), and only `inf`, `infinity` (with a
/// sign) and unsigned `nan`, in any case. It never accepts spaces.
///
/// # Errors
///
/// [`ParseFloatError::Syntax`] for text that isn't a number, and
/// [`ParseFloatError::Range`] for a number too large for an `f64`. A number too small
/// is not an error: it becomes 0.
pub fn parse_go_float(text: &str) -> Result<f64, ParseFloatError> {
    let syntax = || ParseFloatError::Syntax(text.to_owned());
    let range = || ParseFloatError::Range(text.to_owned());
    let bytes = text.as_bytes();
    if let Some((value, used)) = special_float(bytes) {
        return if used == bytes.len() {
            Ok(value)
        } else {
            Err(syntax())
        };
    }
    let Some(read) = read_float(bytes) else {
        return Err(syntax());
    };
    if read.end != bytes.len() {
        return Err(syntax());
    }
    if read.hex {
        return hex_float(&read).ok_or_else(range);
    }
    // The text is a valid decimal number with optional `_`; Rust rounds it correctly.
    let cleaned: String = text.chars().filter(|c| *c != '_').collect();
    match cleaned.parse::<f64>() {
        Ok(value) if value.is_infinite() => Err(range()),
        Ok(value) => Ok(value),
        Err(_) => Err(syntax()),
    }
}

/// Go's `c | 0x20`: folds ASCII capitals (and a few other bytes, which never matter).
fn lower(c: u8) -> u8 {
    c | 0x20
}

/// Go's `special`: `inf`, `infinity` (either with a sign) and `nan` (without one), in
/// any case, with how many bytes they use.
fn special_float(s: &[u8]) -> Option<(f64, usize)> {
    fn prefix_len(s: &[u8], word: &[u8]) -> usize {
        s.iter()
            .zip(word)
            .take_while(|(c, w)| c.to_ascii_lowercase() == **w)
            .count()
    }
    let first = *s.first()?;
    match first {
        b'+' | b'-' | b'i' | b'I' => {
            let signed = matches!(first, b'+' | b'-');
            let rest = if signed { &s[1..] } else { s };
            let mut n = prefix_len(rest, b"infinity");
            // Anything longer than "inf" is fine, but without all of "infinity" only
            // "inf" is used.
            if (4..8).contains(&n) {
                n = 3;
            }
            if n == 3 || n == 8 {
                let value = if first == b'-' {
                    f64::NEG_INFINITY
                } else {
                    f64::INFINITY
                };
                return Some((value, usize::from(signed) + n));
            }
            None
        }
        b'n' | b'N' => (prefix_len(s, b"nan") == 3).then_some((f64::NAN, 3)),
        _ => None,
    }
}

/// What Go's `readFloat` found in a number.
struct ReadFloat {
    /// Up to 19 decimal or 16 hexadecimal digits.
    mantissa: u64,
    /// The power (of 10, or of 2 for a hexadecimal number) to scale it by.
    exp: i64,
    neg: bool,
    /// A digit after the ones kept was not zero.
    trunc: bool,
    hex: bool,
    /// How many bytes are the number.
    end: usize,
}

/// Go's `readFloat`: the syntax of a number, digit by digit. `None` means a syntax error.
fn read_float(s: &[u8]) -> Option<ReadFloat> {
    let mut i = 0;
    let mut underscores = false;
    let mut neg = false;
    match s.first()? {
        b'+' => i += 1,
        b'-' => {
            i += 1;
            neg = true;
        }
        _ => {}
    }
    let (mut base, mut max_mant_digits, mut exp_char, mut hex) = (10_u64, 19, b'e', false);
    if i + 2 < s.len() && s[i] == b'0' && lower(s[i + 1]) == b'x' {
        (base, max_mant_digits, exp_char, hex) = (16, 16, b'p', true);
        i += 2;
    }
    let (mut sawdot, mut sawdigits) = (false, false);
    let (mut nd, mut nd_mant, mut dp) = (0_i64, 0_i64, 0_i64);
    let (mut mantissa, mut trunc) = (0_u64, false);
    while let Some(&c) = s.get(i) {
        if c == b'_' {
            underscores = true;
        } else if c == b'.' {
            if sawdot {
                break;
            }
            sawdot = true;
            dp = nd;
        } else if c.is_ascii_digit() {
            sawdigits = true;
            if c == b'0' && nd == 0 {
                // Leading zeros only move the point.
                dp -= 1;
            } else {
                nd += 1;
                if nd_mant < max_mant_digits {
                    mantissa = mantissa * base + u64::from(c - b'0');
                    nd_mant += 1;
                } else if c != b'0' {
                    trunc = true;
                }
            }
        } else if base == 16 && (b'a'..=b'f').contains(&lower(c)) {
            sawdigits = true;
            nd += 1;
            if nd_mant < max_mant_digits {
                mantissa = mantissa * 16 + u64::from(lower(c) - b'a' + 10);
                nd_mant += 1;
            } else {
                trunc = true;
            }
        } else {
            break;
        }
        i += 1;
    }
    if !sawdigits {
        return None;
    }
    if !sawdot {
        dp = nd;
    }
    if hex {
        dp *= 4;
        nd_mant *= 4;
    }
    if s.get(i).is_some_and(|c| lower(*c) == exp_char) {
        i += 1;
        let mut esign = 1;
        match s.get(i)? {
            b'+' => i += 1,
            b'-' => {
                i += 1;
                esign = -1;
            }
            _ => {}
        }
        if !s.get(i)?.is_ascii_digit() {
            return None;
        }
        let mut e = 0_i64;
        while let Some(&c) = s.get(i) {
            if c == b'_' {
                underscores = true;
            } else if c.is_ascii_digit() {
                // Past 10000 the exact value no longer matters.
                if e < 10_000 {
                    e = e * 10 + i64::from(c - b'0');
                }
            } else {
                break;
            }
            i += 1;
        }
        dp += e * esign;
    } else if hex {
        // A hexadecimal number must have an exponent.
        return None;
    }
    let exp = if mantissa == 0 { 0 } else { dp - nd_mant };
    if underscores && !underscore_ok(&s[..i]) {
        return None;
    }
    Some(ReadFloat {
        mantissa,
        exp,
        neg,
        trunc,
        hex,
        end: i,
    })
}

/// Go's `underscoreOK`: `_` may only separate digits (or follow a `0x` prefix).
fn underscore_ok(s: &[u8]) -> bool {
    // What was seen last: `^` the start, `0` a digit or base prefix, `_`, or `!` anything else.
    let mut saw = b'^';
    let mut i = 0;
    let s = match s.first() {
        Some(b'-' | b'+') => &s[1..],
        _ => s,
    };
    let mut hex = false;
    if s.len() >= 2 && s[0] == b'0' && matches!(lower(s[1]), b'b' | b'o' | b'x') {
        i = 2;
        saw = b'0';
        hex = lower(s[1]) == b'x';
    }
    while let Some(&c) = s.get(i) {
        if c.is_ascii_digit() || (hex && (b'a'..=b'f').contains(&lower(c))) {
            saw = b'0';
        } else if c == b'_' {
            if saw != b'0' {
                return false;
            }
            saw = b'_';
        } else {
            if saw == b'_' {
                return false;
            }
            saw = b'!';
        }
        i += 1;
    }
    saw != b'_'
}

/// Go's `atofHex` for a 64-bit float: rounds `mantissa * 2^exp` to the nearest `f64`
/// (ties to even, with `trunc` meaning a later digit was not zero). `None` means the
/// number is too large.
fn hex_float(read: &ReadFloat) -> Option<f64> {
    const MANT_BITS: u32 = 52;
    const BIAS: i64 = -1023;
    const MAX_EXP: i64 = 1023;
    const MIN_EXP: i64 = BIAS + 1;
    let mut mantissa = read.mantissa;
    // The mantissa is now implicitly divided by 2^52.
    let mut exp = read.exp + i64::from(MANT_BITS);
    // Bring it to a leading 1 bit followed by 52 more, plus two for rounding, the
    // bottom one meaning "that bit or any later bit was not zero".
    while mantissa != 0 && mantissa >> (MANT_BITS + 2) == 0 {
        mantissa <<= 1;
        exp -= 1;
    }
    if read.trunc {
        mantissa |= 1;
    }
    while mantissa >> (MANT_BITS + 3) != 0 {
        mantissa = (mantissa >> 1) | (mantissa & 1);
        exp += 1;
    }
    // A number too small for the exponent range loses bits as a subnormal.
    while mantissa > 1 && exp < MIN_EXP - 2 {
        mantissa = (mantissa >> 1) | (mantissa & 1);
        exp += 1;
    }
    // Round to nearest, ties to even, using the two bottom bits.
    let mut round = mantissa & 3;
    mantissa >>= 2;
    round |= mantissa & 1;
    exp += 2;
    if round == 3 {
        mantissa += 1;
        if mantissa == 1 << (MANT_BITS + 1) {
            mantissa >>= 1;
            exp += 1;
        }
    }
    if mantissa >> MANT_BITS == 0 {
        // Subnormal or zero.
        exp = BIAS;
    }
    if exp > MAX_EXP {
        return None;
    }
    // `exp - BIAS` is in 0..=2046 here, so it fits the 11 exponent bits.
    let biased = u64::try_from(exp - BIAS).unwrap_or(0);
    let mut bits = (mantissa & ((1 << MANT_BITS) - 1)) | (biased << MANT_BITS);
    if read.neg {
        bits |= 1 << 63;
    }
    Some(f64::from_bits(bits))
}
