//! Text handling for the macOS keychain, kept apart from the `security` calls so it is
//! tested on every system.

use super::text_from_bytes;

/// The prefix go-keyring puts before a hex-encoded value.
const HEX_PREFIX: &str = "go-keyring-encoded:";
/// The prefix go-keyring puts before a base64-encoded value.
const BASE64_PREFIX: &str = "go-keyring-base64:";

/// What `security find-generic-password -w` printed, as go-keyring's `Get` reads it:
/// trimmed, and decoded when it has one of go-keyring's prefixes. `None` when the
/// encoded part doesn't decode (an error in Go).
pub(super) fn decode_output(out: &[u8]) -> Option<String> {
    let text = text_from_bytes(out);
    let text = text.trim();
    if let Some(encoded) = text.strip_prefix(HEX_PREFIX) {
        return decode_hex(encoded).map(|bytes| text_from_bytes(&bytes));
    }
    if let Some(encoded) = text.strip_prefix(BASE64_PREFIX) {
        return decode_base64(encoded).map(|bytes| text_from_bytes(&bytes));
    }
    Some(text.to_owned())
}

/// `s` single-quoted for the parser of `security -i` (Go: `securityQuote`).
pub(super) fn security_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r#"'"'"'"#))
}

/// The line Go sends to `security -i` to save a key (Go: `securityAddLine`). `None`
/// when a field holds a line feed, carriage return or NUL: `security` reads one
/// command per line, so a line break would start a second command and NUL cuts the
/// line short. Single quotes protect against neither.
pub(super) fn add_command(service: &str, account: &str, value: &str) -> Option<String> {
    if [service, account, value]
        .iter()
        .any(|field| field.contains(['\n', '\r', '\0']))
    {
        return None;
    }
    Some(format!(
        "add-generic-password -U -s {} -a {} -w {}\n",
        security_quote(service),
        security_quote(account),
        security_quote(value)
    ))
}

/// Go's `hex.DecodeString`: pairs of hex digits in either case.
fn decode_hex(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let (pairs, _) = bytes.as_chunks::<2>();
    pairs
        .iter()
        .map(|&[high, low]| {
            let high = char::from(high).to_digit(16)?;
            let low = char::from(low).to_digit(16)?;
            u8::try_from(high * 16 + low).ok()
        })
        .collect()
}

/// Go's `base64.StdEncoding.DecodeString`: the standard alphabet with `=` padding.
/// Line breaks (`\r` and `\n`) anywhere are skipped, and unused low bits in the last
/// group need not be zero, as in Go.
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let chars: Vec<u8> = text
        .bytes()
        .filter(|c| !matches!(c, b'\r' | b'\n'))
        .collect();
    if !chars.len().is_multiple_of(4) {
        return None;
    }
    let groups = chars.len() / 4;
    let mut out = Vec::with_capacity(groups * 3);
    let (quads, _) = chars.as_chunks::<4>();
    for (index, group) in quads.iter().enumerate() {
        let last = index + 1 == groups;
        let padding = match group {
            [_, _, b'=', b'='] if last => 2,
            [_, _, _, b'='] if last => 1,
            _ => 0,
        };
        let mut bits: u32 = 0;
        for &c in group.get(..4 - padding)? {
            bits = bits << 6 | base64_value(c)?;
        }
        bits <<= 6 * padding;
        let [_, a, b, c] = bits.to_be_bytes();
        out.extend_from_slice(&[a, b, c][..3 - padding]);
    }
    Some(out)
}

fn base64_value(c: u8) -> Option<u32> {
    let value = match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    };
    Some(u32::from(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_trimmed_and_decoded_like_go_keyring() {
        assert_eq!(decode_output(b"sk-plain\n").as_deref(), Some("sk-plain"));
        assert_eq!(decode_output(b"  \n").as_deref(), Some(""));
        // go-keyring's own Set writes base64; macOS shows some values as hex.
        assert_eq!(
            decode_output(b"go-keyring-base64:c2stw6k=\n").as_deref(),
            Some("sk-é")
        );
        assert_eq!(
            decode_output(b"go-keyring-encoded:736B2D6b\n").as_deref(),
            Some("sk-k")
        );
        assert_eq!(decode_output(b"go-keyring-encoded:7").as_deref(), None);
        assert_eq!(decode_output(b"go-keyring-encoded:zz").as_deref(), None);
        assert_eq!(decode_output(b"go-keyring-base64:c2s").as_deref(), None);
        assert_eq!(decode_output(b"\xffkey").as_deref(), Some("\u{fffd}key"));
    }

    // Go's base64.StdEncoding: padding required, line breaks skipped, loose low bits.
    #[test]
    fn base64_matches_go() {
        let ok = |text: &str| decode_base64(text);
        assert_eq!(ok(""), Some(vec![]));
        assert_eq!(ok("YQ=="), Some(b"a".to_vec()));
        assert_eq!(ok("YWI="), Some(b"ab".to_vec()));
        assert_eq!(ok("YWJj"), Some(b"abc".to_vec()));
        assert_eq!(ok("YW\r\nJj\n"), Some(b"abc".to_vec()));
        assert_eq!(ok("YR=="), Some(b"a".to_vec()));
        assert_eq!(ok("+/+/"), Some(vec![0xfb, 0xff, 0xbf]));
        for bad in [
            "YQ", "YQ=", "Y===", "====", "YQ==YQ==", "YWJ=YWJj", "YW-j", "YW Jj",
        ] {
            assert_eq!(ok(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn hex_matches_go() {
        assert_eq!(decode_hex(""), Some(vec![]));
        assert_eq!(decode_hex("00fFaB"), Some(vec![0, 0xff, 0xab]));
        assert_eq!(decode_hex("abc"), None);
        assert_eq!(decode_hex("g0"), None);
        assert_eq!(decode_hex("+1"), None);
    }

    /// Go: `TestSecurityAddLineQuotesEachField`.
    #[test]
    fn the_save_command_quotes_like_go() {
        assert_eq!(security_quote("it's"), r#"'it'"'"'s'"#);
        assert_eq!(
            add_command("svc", "acct", "sk-'x").as_deref(),
            Some("add-generic-password -U -s 'svc' -a 'acct' -w 'sk-'\"'\"'x'\n")
        );
        assert_eq!(
            add_command("agent-orchestra", "open'router", "sk-x").as_deref(),
            Some("add-generic-password -U -s 'agent-orchestra' -a 'open'\"'\"'router' -w 'sk-x'\n")
        );
    }

    /// Go: `TestSecurityAddLineRefusesLineBreaksAndNUL`.
    #[test]
    fn the_save_command_refuses_line_breaks_and_nul() {
        for bad in ["a\nb", "a\rb", "a\0b", "\n", "x\r\n"] {
            for (service, account, value) in [
                (bad, "openrouter", "sk-x"),
                ("agent-orchestra", bad, "sk-x"),
                ("agent-orchestra", "openrouter", bad),
            ] {
                assert_eq!(
                    add_command(service, account, value),
                    None,
                    "{service:?} {account:?}"
                );
            }
        }
    }
}
