//! The saved OpenRouter key in the operating system's keyring (Go:
//! `internal/openrouter/credentials*.go`, and `github.com/zalando/go-keyring` v0.2.8).
//!
//! - **Windows:** the Credential Manager, in the layout Python's keyring uses: a generic
//!   credential named `<service>`, its user name `<account>`, the key in UTF-16LE. When
//!   `<service>` belongs to another user name, `<account>@<service>` is read instead.
//! - **macOS:** the login keychain, through `/usr/bin/security`, the way go-keyring
//!   reads and the way Go saves (plain text, so Python can read it too).
//! - **Linux:** the Secret Service, the way go-keyring reads and saves.
//!
//! The app always uses [`SERVICE`] and [`ACCOUNT`] ([`get_key`] and [`set_key`]). The
//! only test on a real keyring uses a name of its own and needs this crate's
//! `keyring-tests` feature (off by default). Errors never contain the key.

#[cfg(any(target_os = "macos", test))]
mod keychain_text;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use std::error::Error;
use std::fmt;

/// The keyring service the app saves its key under (Go: `KeyringService`).
pub const SERVICE: &str = "agent-orchestra";
/// The keyring account the app saves its key under (Go: `KeyringAccount`).
pub const ACCOUNT: &str = "openrouter";

/// Why a key couldn't be read or saved. The text is Go's `CredentialError`
/// message; the operating system's reason is left out, as in Go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyError {
    /// The key is empty or contains whitespace.
    InvalidKey,
    /// This system has no keyring that Orchestra can use.
    Unavailable,
    /// The keyring failed while reading.
    Read,
    /// The keyring failed while saving.
    Save,
}

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidKey => "The API key must be non-empty and contain no whitespace.",
            Self::Unavailable => "The OS keyring is unavailable.",
            Self::Read => "Unable to read the OpenRouter key from the OS keyring.",
            Self::Save => "Unable to save the OpenRouter key in the OS keyring.",
        })
    }
}

impl Error for KeyError {}

/// A failure inside one keyring.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StoreError {
    /// No keyring on this system (go-keyring's `ErrUnsupportedPlatform`).
    #[cfg_attr(
        any(windows, target_os = "macos", target_os = "linux"),
        allow(dead_code, reason = "only systems without a keyring use it")
    )]
    Unavailable,
    /// Anything else, with the system's reason.
    Other(String),
}

/// One keyring (Go: `secretStore`), replaced by a memory store in tests.
trait Store {
    /// The saved value, or `None` when there is none.
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, StoreError>;
    /// Saves `value`, replacing any saved one.
    fn set(&self, service: &str, account: &str, value: &str) -> Result<(), StoreError>;
}

/// The keyring of this system.
struct Native;

impl Store for Native {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, StoreError> {
        native_get(service, account)
    }

    fn set(&self, service: &str, account: &str, value: &str) -> Result<(), StoreError> {
        native_set(service, account, value)
    }
}

#[cfg(all(windows, test, feature = "keyring-tests"))]
use windows::delete as native_delete;
#[cfg(windows)]
use windows::{get as native_get, set as native_set};

#[cfg(all(target_os = "macos", test, feature = "keyring-tests"))]
use macos::delete as native_delete;
#[cfg(target_os = "macos")]
use macos::{get as native_get, set as native_set};

#[cfg(all(target_os = "linux", test, feature = "keyring-tests"))]
use linux::delete as native_delete;
#[cfg(target_os = "linux")]
use linux::{get as native_get, set as native_set};

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn native_get(_: &str, _: &str) -> Result<Option<String>, StoreError> {
    Err(StoreError::Unavailable)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn native_set(_: &str, _: &str, _: &str) -> Result<(), StoreError> {
    Err(StoreError::Unavailable)
}

#[cfg(all(
    not(any(windows, target_os = "macos", target_os = "linux")),
    test,
    feature = "keyring-tests"
))]
fn native_delete(_: &str, _: &str) -> Result<(), StoreError> {
    Err(StoreError::Unavailable)
}

/// The saved key, or `None` when none is saved (Go: `GetKey`).
///
/// # Errors
///
/// [`KeyError::Unavailable`] or [`KeyError::Read`] when the keyring fails.
pub fn get_key() -> Result<Option<String>, KeyError> {
    get_with(&Native, SERVICE, ACCOUNT)
}

/// Validates and saves `value`, replacing any saved key (Go: `SetKey`).
///
/// # Errors
///
/// [`KeyError::InvalidKey`] for an empty key or one with whitespace, then
/// [`KeyError::Unavailable`] or [`KeyError::Save`] when the keyring fails.
pub fn set_key(value: &str) -> Result<(), KeyError> {
    set_with(&Native, SERVICE, ACCOUNT, value)
}

/// Text from bytes the way Go uses a `string` holding them as text: valid UTF-8 stays
/// as it is, and each byte that isn't part of valid UTF-8 becomes U+FFFD. (Rust's
/// `from_utf8_lossy` may replace several bytes with one U+FFFD.)
#[must_use]
pub fn text_from_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut rest = bytes;
    loop {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                out.push_str(text);
                return out;
            }
            Err(err) => {
                let (valid, after) = rest.split_at(err.valid_up_to());
                out.push_str(std::str::from_utf8(valid).unwrap_or_default());
                out.push(char::REPLACEMENT_CHARACTER);
                rest = after.get(1..).unwrap_or_default();
            }
        }
    }
}

fn get_with(store: &impl Store, service: &str, account: &str) -> Result<Option<String>, KeyError> {
    match store.get(service, account) {
        Ok(value) => Ok(value.filter(|value| !value.is_empty())),
        Err(StoreError::Unavailable) => Err(KeyError::Unavailable),
        Err(StoreError::Other(_)) => Err(KeyError::Read),
    }
}

fn set_with(store: &impl Store, service: &str, account: &str, value: &str) -> Result<(), KeyError> {
    // Go: strings.TrimSpace(value) == "" || strings.IndexFunc(value, isPySpace) >= 0.
    if value.is_empty() || value.chars().any(is_py_space) {
        return Err(KeyError::InvalidKey);
    }
    store.set(service, account, value).map_err(|err| match err {
        StoreError::Unavailable => KeyError::Unavailable,
        StoreError::Other(_) => KeyError::Save,
    })
}

/// Python's `str.isspace` for one character (Go: `isPySpace`): Unicode white space
/// (the same list as Go's `unicode.IsSpace`), plus the separators U+001C to U+001F.
fn is_py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// A memory store (Go: `memoryVault`).
    #[derive(Default)]
    struct Memory {
        stored: RefCell<HashMap<(String, String), String>>,
        fail: bool,
    }

    impl Store for Memory {
        fn get(&self, service: &str, account: &str) -> Result<Option<String>, StoreError> {
            if self.fail {
                return Err(StoreError::Other("details".to_owned()));
            }
            let key = (service.to_owned(), account.to_owned());
            Ok(self.stored.borrow().get(&key).cloned())
        }

        fn set(&self, service: &str, account: &str, value: &str) -> Result<(), StoreError> {
            if self.fail {
                return Err(StoreError::Other("details".to_owned()));
            }
            let key = (service.to_owned(), account.to_owned());
            self.stored.borrow_mut().insert(key, value.to_owned());
            Ok(())
        }
    }

    // Go: TestCredentialsUseKeyringNames.
    #[test]
    fn keys_are_validated_and_errors_hide_the_reason() {
        let mem = Memory::default();
        assert_eq!(get_with(&mem, SERVICE, ACCOUNT), Ok(None));
        assert_eq!(set_with(&mem, SERVICE, ACCOUNT, "test-secret"), Ok(()));
        let key = (SERVICE.to_owned(), ACCOUNT.to_owned());
        assert_eq!(
            mem.stored.borrow().get(&key).map(String::as_str),
            Some("test-secret")
        );
        assert_eq!(
            get_with(&mem, SERVICE, ACCOUNT),
            Ok(Some("test-secret".to_owned()))
        );
        for bad in [
            "",
            "  ",
            "has space",
            "tab\t",
            "x\u{1c}",
            "line\n",
            "nbsp\u{a0}x",
        ] {
            let err = set_with(&mem, SERVICE, ACCOUNT, bad);
            assert_eq!(err, Err(KeyError::InvalidKey), "{bad:?}");
        }
        assert_eq!(
            KeyError::InvalidKey.to_string(),
            "The API key must be non-empty and contain no whitespace."
        );
        let failing = Memory {
            fail: true,
            ..Memory::default()
        };
        let err = set_with(&failing, SERVICE, ACCOUNT, "test-secret");
        assert_eq!(err, Err(KeyError::Save));
        assert_eq!(
            KeyError::Save.to_string(),
            "Unable to save the OpenRouter key in the OS keyring."
        );
        let err = get_with(&failing, SERVICE, ACCOUNT);
        assert_eq!(err, Err(KeyError::Read));
        assert_eq!(
            KeyError::Read.to_string(),
            "Unable to read the OpenRouter key from the OS keyring."
        );
    }

    #[test]
    fn an_empty_saved_value_is_no_key() {
        let mem = Memory::default();
        let key = (SERVICE.to_owned(), ACCOUNT.to_owned());
        mem.stored.borrow_mut().insert(key, String::new());
        assert_eq!(get_with(&mem, SERVICE, ACCOUNT), Ok(None));
    }

    // Go's unicode.IsSpace list (Latin-1 and the White_Space table), plus U+001C-U+001F.
    #[test]
    fn py_space_matches_go() {
        let spaces = [
            0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x1c, 0x1d, 0x1e, 0x1f, 0x20, 0x85, 0xa0, 0x1680, 0x2000,
            0x2001, 0x2002, 0x2003, 0x2004, 0x2005, 0x2006, 0x2007, 0x2008, 0x2009, 0x200a, 0x2028,
            0x2029, 0x202f, 0x205f, 0x3000,
        ];
        for code in 0..=0x10_ffff_u32 {
            let Some(c) = char::from_u32(code) else {
                continue;
            };
            assert_eq!(is_py_space(c), spaces.contains(&code), "U+{code:04X}");
        }
    }

    #[test]
    fn text_from_bytes_replaces_each_bad_byte_like_go() {
        assert_eq!(text_from_bytes(b"abc"), "abc");
        assert_eq!(text_from_bytes("é".as_bytes()), "é");
        // A cut-off three-byte character is two bad bytes in Go: two U+FFFD.
        assert_eq!(text_from_bytes(b"a\xe2\x82b"), "a\u{fffd}\u{fffd}b");
        assert_eq!(text_from_bytes(b"\xff\xfe"), "\u{fffd}\u{fffd}");
        assert_eq!(text_from_bytes(b"\xed\xa0\x80"), "\u{fffd}\u{fffd}\u{fffd}");
        assert_eq!(text_from_bytes(b""), "");
    }
}

/// The real keyring, with a made-up key under a name of its own, never the app's. A failure
/// shows the keyring's own error, which the app hides.
#[cfg(all(test, feature = "keyring-tests"))]
mod keyring_tests {
    use super::*;

    const SERVICE: &str = "agent-orchestra-keyring-test";

    #[test]
    #[ignore = "needs the system's real keyring"]
    fn a_key_is_saved_read_replaced_and_deleted() {
        native_delete(SERVICE, "one").unwrap();
        native_delete(SERVICE, "two").unwrap();
        assert_eq!(native_get(SERVICE, "one").unwrap(), None);
        for key in ["sk-or-v1-made-up", "ünï-中文-🎉", "sk-or-v1-made-up-again"] {
            set_with(&Native, SERVICE, "one", key).unwrap();
            assert_eq!(
                get_with(&Native, SERVICE, "one").unwrap().as_deref(),
                Some(key)
            );
        }
        for bad in ["", "two words", "line\n"] {
            assert!(set_with(&Native, SERVICE, "one", bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            get_with(&Native, SERVICE, "one").unwrap().as_deref(),
            Some("sk-or-v1-made-up-again")
        );
        assert_eq!(native_get(SERVICE, "two").unwrap(), None);
        // Windows keeps the first key under another name when a second user has one.
        set_with(&Native, SERVICE, "two", "sk-or-v1-made-up-two").unwrap();
        for (account, key) in [
            ("one", "sk-or-v1-made-up-again"),
            ("two", "sk-or-v1-made-up-two"),
        ] {
            assert_eq!(native_get(SERVICE, account).unwrap().as_deref(), Some(key));
        }
        native_delete(SERVICE, "one").unwrap();
        native_delete(SERVICE, "two").unwrap();
        assert_eq!(native_get(SERVICE, "one").unwrap(), None);
        assert_eq!(native_get(SERVICE, "two").unwrap(), None);
    }
}
