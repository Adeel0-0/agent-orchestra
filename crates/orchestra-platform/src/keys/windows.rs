//! The Windows Credential Manager, in the layout Python's keyring (`WinVaultKeyring`)
//! uses (Go: `internal/openrouter/credentials_windows.go`):
//!
//! - a generic credential, target name `<service>`, user name `<account>`, the key in
//!   UTF-16LE without a byte order mark, saved for the user (`CRED_PERSIST_ENTERPRISE`);
//! - when the `<service>` target belongs to another user name, the fallback target
//!   `<account>@<service>` is read instead.
//!
//! This module calls Windows directly, so our own `unsafe` code is allowed here (owner,
//! 2026-12-03). Each `unsafe` block does one thing and says why it is sound.
#![allow(unsafe_code)]

use std::io;
use std::ptr;

use windows_sys::Win32::Foundation::ERROR_NOT_FOUND;
use windows_sys::Win32::Security::Credentials::{
    CRED_PERSIST_ENTERPRISE, CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW, CredWriteW,
};

use super::{StoreError, text_from_bytes};
use crate::text::os_message;

/// The comment Go writes on each credential.
const COMMENT: &str = "Stored by Agent Orchestra";

/// What one target holds (Go: `storedCredential`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stored {
    user: String,
    blob: Vec<u8>,
}

/// Reads and writes whole targets, replaced in tests so they never touch the real store
/// (Go: `credRead` and `credWrite`).
trait Targets {
    fn read(&self, target: &str) -> io::Result<Option<Stored>>;
    fn write(&self, target: &str, user: &str, blob: &[u8]) -> io::Result<()>;
}

/// The real Credential Manager.
struct Vault;

impl Targets for Vault {
    fn read(&self, target: &str) -> io::Result<Option<Stored>> {
        cred_read(target)
    }

    fn write(&self, target: &str, user: &str, blob: &[u8]) -> io::Result<()> {
        cred_write(target, user, blob)
    }
}

fn store_error(err: &io::Error) -> StoreError {
    StoreError::Other(os_message(err))
}

pub(super) fn get(service: &str, account: &str) -> Result<Option<String>, StoreError> {
    get_from(&Vault, service, account).map_err(|err| store_error(&err))
}

pub(super) fn set(service: &str, account: &str, value: &str) -> Result<(), StoreError> {
    set_in(&Vault, service, account, value).map_err(|err| store_error(&err))
}

/// Deletes the targets `<service>` and `<account>@<service>`. A missing one is fine.
#[cfg(all(test, feature = "keyring-tests"))]
pub(super) fn delete(service: &str, account: &str) -> Result<(), StoreError> {
    for target in [service.to_owned(), compound_name(account, service)] {
        cred_delete(&target).map_err(|err| store_error(&err))?;
    }
    Ok(())
}

fn compound_name(account: &str, service: &str) -> String {
    format!("{account}@{service}")
}

/// Go: `nativeStore.Get`.
fn get_from(vault: &impl Targets, service: &str, account: &str) -> io::Result<Option<String>> {
    let mut cred = vault.read(service)?;
    if cred
        .as_ref()
        .is_none_or(|cred| !account.is_empty() && cred.user != account)
    {
        cred = vault.read(&compound_name(account, service))?;
    }
    Ok(cred.map(|cred| decode_blob(&cred.blob)))
}

/// Go: `nativeStore.Set`. A credential in the service target that belongs to another
/// user name is first kept under its compound name, as Python keyring does. (Python
/// also copies our own previous key there; Go doesn't, and neither does this.)
fn set_in(vault: &impl Targets, service: &str, account: &str, value: &str) -> io::Result<()> {
    if let Some(existing) = vault.read(service)?
        && existing.user != account
    {
        let target = compound_name(&existing.user, service);
        vault.write(&target, &existing.user, &existing.blob)?;
    }
    vault.write(service, account, &encode_blob(value))
}

/// UTF-16LE without a byte order mark (Go: `encodeBlob`).
fn encode_blob(value: &str) -> Vec<u8> {
    value.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// Python keyring's `DecodingCredential.value` (Go: `decodeBlob`): UTF-16, little
/// endian unless a byte order mark says otherwise, when the length is even and the
/// units are valid; else UTF-8; else UTF-8 with each bad byte replaced.
fn decode_blob(blob: &[u8]) -> String {
    if blob.len().is_multiple_of(2) {
        let (data, big_endian) = match blob {
            [0xFF, 0xFE, rest @ ..] => (rest, false),
            [0xFE, 0xFF, rest @ ..] => (rest, true),
            _ => (blob, false),
        };
        let (pairs, _) = data.as_chunks::<2>();
        let units: Vec<u16> = pairs
            .iter()
            .map(|&pair| {
                if big_endian {
                    u16::from_be_bytes(pair)
                } else {
                    u16::from_le_bytes(pair)
                }
            })
            .collect();
        if let Ok(text) = String::from_utf16(&units) {
            return text;
        }
    }
    text_from_bytes(blob)
}

/// `text` as a NUL-terminated UTF-16 string. Text with a NUL can't be passed (Go:
/// `UTF16PtrFromString` fails with `EINVAL`).
fn wide(text: &str) -> io::Result<Vec<u16>> {
    if text.contains('\0') {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    Ok(text.encode_utf16().chain([0]).collect())
}

/// Frees a credential that `CredReadW` returned.
struct Credential(*mut CREDENTIALW);

impl Drop for Credential {
    fn drop(&mut self) {
        // SAFETY: the pointer came from a successful `CredReadW` and is freed only here.
        unsafe { CredFree(self.0.cast()) };
    }
}

/// Go: `winCredRead`. A missing target is `None`.
fn cred_read(target: &str) -> io::Result<Option<Stored>> {
    let name = wide(target)?;
    let mut raw: *mut CREDENTIALW = ptr::null_mut();
    // SAFETY: `name` is NUL-terminated and outlives the call, and `raw` is a writable
    // pointer that the call fills.
    let ok = unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &raw mut raw) };
    if ok == 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == i32::try_from(ERROR_NOT_FOUND).ok() {
            return Ok(None);
        }
        return Err(err);
    }
    let owned = Credential(raw);
    // SAFETY: the call succeeded, so the pointer is a valid credential that stays
    // allocated until `owned` is dropped at the end of this function.
    let cred = unsafe { &*owned.0 };
    let size = usize::try_from(cred.CredentialBlobSize).unwrap_or(0);
    let blob = if size == 0 || cred.CredentialBlob.is_null() {
        Vec::new()
    } else {
        // SAFETY: the credential's blob holds `CredentialBlobSize` bytes, owned by the
        // credential, which is still allocated.
        unsafe { std::slice::from_raw_parts(cred.CredentialBlob, size) }.to_vec()
    };
    let user = wide_to_string(cred.UserName);
    Ok(Some(Stored { user, blob }))
}

/// A NUL-terminated UTF-16 string, with unpaired surrogates replaced (Go:
/// `UTF16PtrToString`). A null pointer is the empty string.
fn wide_to_string(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    let mut len = 0;
    loop {
        // SAFETY: `text` is a NUL-terminated string in a credential that is still
        // allocated, and the loop stops at the NUL, so `len` is inside it.
        let unit = unsafe { text.add(len) };
        // SAFETY: `unit` is inside the string (above), and the string is u16-aligned.
        if unsafe { unit.read() } == 0 {
            break;
        }
        len += 1;
    }
    // SAFETY: the first `len` units were just read, so they are inside the string.
    let units = unsafe { std::slice::from_raw_parts(text, len) };
    String::from_utf16_lossy(units)
}

/// Go: `winCredWrite`.
fn cred_write(target: &str, user: &str, blob: &[u8]) -> io::Result<()> {
    let mut target = wide(target)?;
    let mut user = wide(user)?;
    let mut comment = wide(COMMENT)?;
    let mut blob = blob.to_vec();
    let size =
        u32::try_from(blob.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        Comment: comment.as_mut_ptr(),
        UserName: user.as_mut_ptr(),
        Persist: CRED_PERSIST_ENTERPRISE,
        CredentialBlobSize: size,
        CredentialBlob: if blob.is_empty() {
            ptr::null_mut()
        } else {
            blob.as_mut_ptr()
        },
        ..CREDENTIALW::default()
    };
    // SAFETY: every pointer in `cred` points into a buffer above that outlives the
    // call, the strings are NUL-terminated, and the blob has `size` bytes.
    let ok = unsafe { CredWriteW(&raw const cred, 0) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Deletes one generic target. A missing one is fine (the test tool's own code in Go).
#[cfg(all(test, feature = "keyring-tests"))]
fn cred_delete(target: &str) -> io::Result<()> {
    let name = wide(target)?;
    // SAFETY: `name` is NUL-terminated and outlives the call.
    let ok = unsafe {
        windows_sys::Win32::Security::Credentials::CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0)
    };
    if ok == 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() != i32::try_from(ERROR_NOT_FOUND).ok() {
            return Err(err);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// A memory store, so these tests never touch the real one (Go: `fakeCredStore`).
    #[derive(Default)]
    struct Fake(RefCell<HashMap<String, Stored>>);

    impl Fake {
        fn put(&self, target: &str, user: &str, blob: Vec<u8>) {
            let stored = Stored {
                user: user.to_owned(),
                blob,
            };
            self.0.borrow_mut().insert(target.to_owned(), stored);
        }

        fn at(&self, target: &str) -> Option<Stored> {
            self.0.borrow().get(target).cloned()
        }
    }

    impl Targets for Fake {
        fn read(&self, target: &str) -> io::Result<Option<Stored>> {
            Ok(self.at(target))
        }

        fn write(&self, target: &str, user: &str, blob: &[u8]) -> io::Result<()> {
            self.put(target, user, blob.to_vec());
            Ok(())
        }
    }

    // Go: TestWindowsVaultUsesPythonKeyringLayout.
    #[test]
    fn uses_python_keyring_layout() -> io::Result<()> {
        let fake = Fake::default();
        set_in(&fake, "agent-orchestra", "openrouter", "sk-é")?;
        let want = Stored {
            user: "openrouter".to_owned(),
            blob: vec![b's', 0, b'k', 0, b'-', 0, 0xE9, 0],
        };
        assert_eq!(fake.at("agent-orchestra"), Some(want));
        let got = get_from(&fake, "agent-orchestra", "openrouter")?;
        assert_eq!(got.as_deref(), Some("sk-é"));
        Ok(())
    }

    // Go: TestWindowsVaultReadsPythonCompoundTargetAndKeepsOtherUser.
    #[test]
    fn reads_compound_target_and_keeps_other_user() -> io::Result<()> {
        let fake = Fake::default();
        fake.put("agent-orchestra", "someone-else", encode_blob("theirs"));
        fake.put(
            "openrouter@agent-orchestra",
            "openrouter",
            encode_blob("ours"),
        );
        let got = get_from(&fake, "agent-orchestra", "openrouter")?;
        assert_eq!(got.as_deref(), Some("ours"));
        set_in(&fake, "agent-orchestra", "openrouter", "new")?;
        let moved = fake
            .at("someone-else@agent-orchestra")
            .map(|s| decode_blob(&s.blob));
        assert_eq!(moved.as_deref(), Some("theirs"));
        let got = get_from(&fake, "agent-orchestra", "openrouter")?;
        assert_eq!(got.as_deref(), Some("new"));
        Ok(())
    }

    #[test]
    fn a_missing_target_is_none_and_an_empty_account_skips_the_fallback() -> io::Result<()> {
        let fake = Fake::default();
        assert_eq!(get_from(&fake, "svc", "openrouter")?, None);
        fake.put("svc", "someone", encode_blob("theirs"));
        fake.put("@svc", "", encode_blob("fallback"));
        assert_eq!(get_from(&fake, "svc", "")?.as_deref(), Some("theirs"));
        Ok(())
    }

    // Go: TestDecodeBlobFallsBackToUTF8.
    #[test]
    fn decode_blob_falls_back_to_utf8() -> io::Result<()> {
        assert_eq!(decode_blob(b"abc"), "abc");
        assert_eq!(decode_blob(&[0xFF, 0xFE, b'k', 0]), "k");
        assert_eq!(decode_blob(&[0xFE, 0xFF, 0, b'k']), "k");
        assert_eq!(decode_blob(&[]), "");
        // An unpaired surrogate is not UTF-16, so the bytes are read as UTF-8.
        assert_eq!(decode_blob(&[0x00, 0xD8, b'a', 0]), "\0\u{fffd}a\0");
        assert_eq!(decode_blob(&[0x41, 0xD8, 0xFF]), "A\u{fffd}\u{fffd}");
        // A target that does not exist is no key. (The real store's ERROR_NOT_FOUND is
        // covered by `keys::keyring_tests`, which reads before anything is saved.)
        assert_eq!(get_from(&Fake::default(), "missing", "nobody")?, None);
        Ok(())
    }

    #[test]
    fn names_with_a_nul_are_refused() {
        assert!(wide("a\0b").is_err());
        assert_eq!(
            wide("ab").ok(),
            Some(vec![u16::from(b'a'), u16::from(b'b'), 0])
        );
    }
}
