//! UTF-8 decoding with replacement, like Python's `errors="replace"` (Go:
//! `utf8Decoder`, `decodeReplace`).

/// An incremental UTF-8 decoder with replacement, holding back an incomplete sequence
/// at the end of a chunk (Go: `utf8Decoder`).
#[derive(Debug, Default)]
pub(super) struct Utf8Decoder {
    pending: Vec<u8>,
}

impl Utf8Decoder {
    /// Decodes `b` after what was held back; `last` decodes everything.
    pub(super) fn decode(&mut self, b: &[u8], last: bool) -> String {
        let mut data = std::mem::take(&mut self.pending);
        data.extend_from_slice(b);
        if !last {
            let cut = incomplete_tail(&data);
            if cut < data.len() {
                self.pending = data.split_off(cut);
            }
        }
        decode_replace(&data)
    }
}

/// Where a trailing, still completable sequence starts (Go: `incompleteTail`).
fn incomplete_tail(b: &[u8]) -> usize {
    for back in 1..=3.min(b.len()) {
        let i = b.len() - back;
        if b[i] < 0x80 {
            return b.len();
        }
        if b[i] >= 0xC0 {
            let need = seq_len(b[i]);
            if need > back && valid_prefix(&b[i..]) == back {
                return i;
            }
            return b.len();
        }
    }
    b.len()
}

/// Decodes `b`, replacing each maximal invalid subpart with U+FFFD (Go:
/// `decodeReplace`, Python's `errors="replace"`).
pub(super) fn decode_replace(b: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(b) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let need = seq_len(b[i]).max(1);
        let valid = valid_prefix(&b[i..]);
        if b[i] < 0x80 {
            out.push(char::from(b[i]));
            i += 1;
        } else if need > 1 && valid == need {
            // A whole, valid sequence.
            out.push_str(std::str::from_utf8(&b[i..i + need]).unwrap_or("\u{fffd}"));
            i += need;
        } else {
            out.push('\u{fffd}');
            i += valid.max(1);
        }
    }
    out
}

/// How long the sequence led by `lead` is, or 0 if it can't lead one (Go: `seqLen`).
fn seq_len(lead: u8) -> usize {
    match lead {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => 0,
    }
}

/// The length of the longest prefix of `b` that starts a valid sequence (lead byte plus
/// allowed continuation bytes), at most the full length (Go: `validPrefix`).
fn valid_prefix(b: &[u8]) -> usize {
    let need = seq_len(b[0]);
    if need == 0 {
        return 1;
    }
    let mut n = 1;
    while n < need && n < b.len() {
        let c = b[n];
        let (mut lo, mut hi) = (0x80, 0xBF);
        if n == 1 {
            match b[0] {
                0xE0 => lo = 0xA0,
                0xED => hi = 0x9F,
                0xF0 => lo = 0x90,
                0xF4 => hi = 0x8F,
                _ => {}
            }
        }
        if c < lo || c > hi {
            break;
        }
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Go: `TestMaximalSubpartReplacement`.
    #[test]
    fn maximal_subpart_replacement() {
        assert_eq!(decode_replace(b"a\xe2\x82b"), "a\u{fffd}b");
        let mut d = Utf8Decoder::default();
        let mut got = d.decode(b"x\xc3", false);
        got += &d.decode(b"\xa9", false);
        assert_eq!(got, "x\u{e9}");
        let mut got = d.decode(b"\xc3", false);
        got += &d.decode(&[], true);
        assert_eq!(got, "\u{fffd}");
    }

    /// The same replacements as Go's per-rune loop for a mix of bad bytes.
    #[test]
    fn invalid_bytes_are_replaced_like_go() {
        assert_eq!(decode_replace(b"\xff\xfe"), "\u{fffd}\u{fffd}");
        assert_eq!(decode_replace(b"\xed\xa0\x80"), "\u{fffd}\u{fffd}\u{fffd}");
        assert_eq!(decode_replace(b"\xf0\x9f\x98"), "\u{fffd}");
        assert_eq!(decode_replace(b"\xc0\xaf"), "\u{fffd}\u{fffd}");
        assert_eq!(decode_replace(b"\xc3\xa9\x80"), "é\u{fffd}");
    }
}
