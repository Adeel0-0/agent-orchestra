//! The UI files and the one-use bootstrap nonces, copied from Go's
//! `internal/app/ui.go`.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Bytes;

use crate::gojson::Value;

/// How long a nonce lives at most (Go's `bootstrapTTL`).
pub const BOOTSTRAP_TTL: Duration = Duration::from_secs(60);

/// How many nonces live at once; issuing more evicts the oldest (Go's
/// `maxBootstrapNonces`).
pub const MAX_BOOTSTRAP_NONCES: usize = 16;

/// The random source failed (Go panics: "crypto/rand failed").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RandomError;

impl fmt::Display for RandomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the operating system's random generator failed")
    }
}

impl std::error::Error for RandomError {}

/// Python's `secrets.token_urlsafe(n)` (Go's `tokenURLSafe`): `n` random bytes in
/// unpadded URL-safe base64.
///
/// # Errors
///
/// [`RandomError`] if the operating system's random generator fails.
pub fn token_urlsafe(n: usize) -> Result<String, RandomError> {
    let mut bytes = vec![0u8; n];
    getrandom::fill(&mut bytes).map_err(|_| RandomError)?;
    Ok(base64_url(&bytes))
}

/// Unpadded URL-safe base64 (Go's `base64.RawURLEncoding`).
fn base64_url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, &b)| acc | u32::from(b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            let index = (n >> (18 - 6 * i)) & 0x3f;
            out.push(char::from(ALPHABET[index as usize]));
        }
    }
    out
}

/// One-use, short-lived nonces the launcher puts in the page address's fragment; the
/// page trades one for the launch token (Go's `BootstrapTokens`). Its `Debug` shows
/// only how many there are.
#[derive(Default)]
pub struct BootstrapTokens {
    inner: Mutex<Nonces>,
}

impl fmt::Debug for BootstrapTokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let live = self
            .inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .expiry
            .len();
        f.debug_struct("BootstrapTokens")
            .field("nonces", &live)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Nonces {
    expiry: HashMap<String, Instant>,
    /// Issue order, to evict the oldest.
    order: Vec<String>,
}

impl BootstrapTokens {
    /// An empty set.
    pub fn new() -> Self {
        Self::default()
    }

    /// A new nonce valid for `min(ttl, 60 s)`. At most 16 live nonces exist; issuing
    /// more evicts the oldest.
    ///
    /// # Errors
    ///
    /// [`RandomError`] if the random generator fails.
    pub fn issue(&self, ttl: Duration) -> Result<String, RandomError> {
        let nonce = token_urlsafe(32)?;
        let mut nonces = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        let Nonces { expiry, order } = &mut *nonces;
        order.retain(|n| match expiry.get(n) {
            Some(exp) if *exp > now => true,
            _ => {
                expiry.remove(n);
                false
            }
        });
        if order.len() >= MAX_BOOTSTRAP_NONCES {
            let oldest = order.remove(0);
            expiry.remove(&oldest);
        }
        expiry.insert(nonce.clone(), now + ttl.min(BOOTSTRAP_TTL));
        order.push(nonce.clone());
        Ok(nonce)
    }

    /// Removes `nonce` and says whether it was live (Go's `Consume`). Anything but a
    /// string of 24 to 128 characters is refused without a lookup.
    pub fn consume(&self, nonce: Option<&Value>) -> bool {
        let Some(Value::String(nonce)) = nonce else {
            return false;
        };
        let length = nonce.chars().count();
        if !(24..=128).contains(&length) {
            return false;
        }
        let mut nonces = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(exp) = nonces.expiry.remove(nonce) else {
            return false;
        };
        nonces.order.retain(|n| n != nonce);
        Instant::now() < exp
    }

    /// How many nonces are stored (for tests).
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .expiry
            .len()
    }

    /// When `nonce` expires (for tests).
    #[cfg(test)]
    pub(crate) fn expiry(&self, nonce: &str) -> Option<Instant> {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .expiry
            .get(nonce)
            .copied()
    }
}

/// The UI has no `index.html` or no `assets` folder (Go's `ErrUIAssetsMissing`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiAssetsMissing;

impl fmt::Display for UiAssetsMissing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "UI assets are missing. Build web/ with npm ci and npm run build, or install a packaged wheel.",
        )
    }
}

impl std::error::Error for UiAssetsMissing {}

/// The built UI: regular files by their slash-separated name (`index.html`,
/// `assets/...`). Like Go's `embed.FS`, files have no modification time.
#[derive(Clone, Debug, Default)]
pub struct Web {
    files: BTreeMap<String, Bytes>,
}

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/web_files.rs"));
}

impl Web {
    /// The UI built into this program from `internal/webui/dist` (Go's `webui.FS()`).
    pub fn embedded() -> Self {
        Self::from_files(
            embedded::FILES
                .iter()
                .map(|(name, data)| ((*name).to_owned(), Cow::Borrowed(*data))),
        )
    }

    /// A UI made of these files (for tests and tools).
    pub fn from_files(files: impl IntoIterator<Item = (String, Cow<'static, [u8]>)>) -> Self {
        Self {
            files: files
                .into_iter()
                .map(|(name, data)| {
                    let data = match data {
                        Cow::Borrowed(data) => Bytes::from_static(data),
                        Cow::Owned(data) => Bytes::from(data),
                    };
                    (name, data)
                })
                .collect(),
        }
    }

    /// The regular file `name`, if there is one (Go: `fs.ValidPath`, `Open`, and a
    /// regular-file check; a folder or any other name is `None`).
    pub fn file(&self, name: &[u8]) -> Option<Bytes> {
        let name = std::str::from_utf8(name).ok()?;
        self.files.get(name).cloned()
    }

    /// Every file name.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }

    /// Go's `checkWebAssets`: `index.html` must be a file and `assets` a folder.
    ///
    /// # Errors
    ///
    /// [`UiAssetsMissing`] if either is missing.
    pub fn check(&self) -> Result<(), UiAssetsMissing> {
        let has_assets = self.files.keys().any(|name| name.starts_with("assets/"));
        if self.files.contains_key("index.html") && has_assets {
            Ok(())
        } else {
            Err(UiAssetsMissing)
        }
    }
}

/// Go's `webTypes`: the content type for a file name's extension, in any case.
const WEB_TYPES: &[(&str, &str)] = &[
    (".html", "text/html; charset=utf-8"),
    (".js", "text/javascript; charset=utf-8"),
    (".mjs", "text/javascript; charset=utf-8"),
    (".css", "text/css; charset=utf-8"),
    (".json", "application/json"),
    (".map", "application/json"),
    (".svg", "image/svg+xml"),
    (".png", "image/png"),
    (".jpg", "image/jpeg"),
    (".jpeg", "image/jpeg"),
    (".gif", "image/gif"),
    (".webp", "image/webp"),
    (".ico", "image/x-icon"),
    (".woff", "font/woff"),
    (".woff2", "font/woff2"),
    (".ttf", "font/ttf"),
    (".txt", "text/plain; charset=utf-8"),
    (".wasm", "application/wasm"),
];

/// Go's `contentType`. Go falls back to the system's MIME table
/// (`mime.TypeByExtension`) for other extensions; the built UI has none, which a test
/// checks, so this returns `application/octet-stream` for them.
pub fn content_type(name: &[u8]) -> &'static str {
    let ext = extension(name).to_ascii_lowercase();
    WEB_TYPES
        .iter()
        .find(|(e, _)| e.as_bytes() == ext.as_slice())
        .map_or("application/octet-stream", |(_, t)| t)
}

/// Go's `path.Ext`: from the last `.` in the last element, or empty.
fn extension(name: &[u8]) -> &[u8] {
    for (i, &b) in name.iter().enumerate().rev() {
        match b {
            b'/' => return &[],
            b'.' => return &name[i..],
            _ => {}
        }
    }
    &[]
}

#[cfg(test)]
#[path = "ui_tests.rs"]
mod tests;
