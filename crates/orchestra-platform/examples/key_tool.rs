//! A test tool that saves, reads and deletes a key in the real OS keyring with the Rust
//! code. It is the Rust match for `tests/parity/keytool` (Go), which documents the
//! commands. As an example, it is never built into a release.
//!
//! ```text
//! key_tool save <service> [<account>]    saves stdin exactly as given; prints "ok"
//! key_tool read <service> [<account>]    prints "found <bytes> <sha256>" or "none"
//! key_tool delete <service> [<account>]  removes what read could find; prints "ok"
//! ```
//!
//! `<service>` must be exactly `agent-orchestra-parity-test` and `<account>` exactly
//! `openrouter` (the default) or `parity-other`. This is an allowlist, checked before
//! any keyring call, so the tool can never reach the app's own entry. `<bytes>` is the
//! key's length in UTF-8 bytes and `<sha256>` the first 12 lower-case hex digits of the
//! SHA-256 of those bytes; the key itself is never printed. A keyring or validation
//! failure prints `error: <message>` and exits with 1. Wrong arguments, including
//! arguments that aren't valid Unicode, exit with 2.
//!
//! Build it with `cargo build -p orchestra-platform --features parity-tools --example
//! key_tool`.

use std::io::Read;
use std::process::ExitCode;

use orchestra_platform::keys;

/// The only service the tool accepts.
const TEST_SERVICE: &str = "agent-orchestra-parity-test";
/// The only accounts the tool accepts.
const TEST_ACCOUNTS: [&str; 2] = ["openrouter", "parity-other"];
/// How many hex digits of the SHA-256 are printed.
const HASH_DIGITS: usize = 12;

fn main() -> ExitCode {
    let Ok(args) = std::env::args_os()
        .skip(1)
        .map(std::ffi::OsString::into_string)
        .collect::<Result<Vec<String>, _>>()
    else {
        return usage();
    };
    let (command, service, account) = match args.as_slice() {
        [command, service] => (command, service, keys::ACCOUNT),
        [command, service, account] => (command, service, account.as_str()),
        _ => return usage(),
    };
    // An allowlist, not a denylist, so this tool can never reach the real key.
    if service != TEST_SERVICE || !TEST_ACCOUNTS.contains(&account) {
        return usage();
    }
    let result = match command.as_str() {
        "save" => save(service, account),
        "read" => keys::get_key_at(service, account)
            .map(|key| describe(key.as_deref()))
            .map_err(|err| err.to_string()),
        "delete" => keys::delete_key_at(service, account)
            .map(|()| "ok".to_owned())
            .map_err(|err| err.to_string()),
        _ => return usage(),
    };
    match result {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            println!("error: {err}");
            ExitCode::from(1)
        }
    }
}

/// Saves stdin exactly as given, the way the app saves a key.
fn save(service: &str, account: &str) -> Result<String, String> {
    let mut value = Vec::new();
    std::io::stdin()
        .read_to_end(&mut value)
        .map_err(|err| err.to_string())?;
    keys::set_key_at(service, account, &keys::text_from_bytes(&value))
        .map_err(|err| err.to_string())?;
    Ok("ok".to_owned())
}

/// Shows a key without revealing it.
fn describe(key: Option<&str>) -> String {
    match key {
        None => "none".to_owned(),
        Some(key) => {
            let hex: String = sha256(key.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            format!("found {} {}", key.len(), &hex[..HASH_DIGITS])
        }
    }
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: key_tool save|read|delete agent-orchestra-parity-test [openrouter|parity-other]"
    );
    ExitCode::from(2)
}

/// SHA-256 round constants (FIPS 180-4, 4.2.2).
const K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

/// SHA-256 initial hash value (FIPS 180-4, 5.3.3).
const H0: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

/// SHA-256 of `data` (FIPS 180-4). No hashing crate is approved, and the tool only
/// hashes short keys, so this small version is enough.
fn sha256(data: &[u8]) -> [u8; 32] {
    let mut message = data.to_vec();
    let bit_len = u64::try_from(data.len())
        .unwrap_or(u64::MAX)
        .wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());
    let mut h = H0;
    for block in message.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (word, bytes) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(*bytes);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for (k, w) in K.iter().zip(w) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(*k)
                .wrapping_add(w);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (value, add) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *value = value.wrapping_add(add);
        }
    }
    let mut out = [0u8; 32];
    for (bytes, value) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        bytes.copy_from_slice(&value.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(data: &[u8]) -> String {
        sha256(data).iter().map(|b| format!("{b:02x}")).collect()
    }

    // Known answers from FIPS 180-4 examples and NIST's test vectors.
    #[test]
    fn sha256_matches_known_vectors() {
        let cases: [(&[u8], &str); 4] = [
            (
                b"",
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            (
                b"abc",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            (
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            ),
            (
                b"The quick brown fox jumps over the lazy dog",
                "d7a8fbb307d7809469ca9abcb0082e4f8d5651e46d3cdb762d02d0bf37c9e592",
            ),
        ];
        for (data, want) in cases {
            assert_eq!(hex(data), want);
        }
        // One million "a" (NIST), crossing many blocks.
        let million = vec![b'a'; 1_000_000];
        assert_eq!(
            hex(&million),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
        // Lengths around the padding boundary.
        assert_eq!(
            hex(&[b'a'; 55]),
            "9f4390f8d30c2dd92ec9f095b65e2b9ae9b0a925a5258e241c9f1e910f734318"
        );
        assert_eq!(
            hex(&[b'a'; 56]),
            "b35439a4ac6f0948b6d6f9e3c6af0f5f590ce20f1bde7090ef7970686ec6738a"
        );
        assert_eq!(
            hex(&[b'a'; 64]),
            "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb"
        );
    }

    #[test]
    fn keys_are_described_without_being_shown() {
        assert_eq!(describe(None), "none");
        // Go: found("sk-or-v1-FAKE-parity-0000") in tests/parity/keys_test.go.
        let key = "sk-or-v1-FAKE-parity-0000";
        let digest = hex(key.as_bytes());
        assert_eq!(describe(Some(key)), format!("found 25 {}", &digest[..12]));
        assert_eq!(
            describe(Some("é")),
            "found 2 ".to_owned() + &hex("é".as_bytes())[..12]
        );
    }
}
