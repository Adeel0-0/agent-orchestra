//! Pasted images, copied from Go's `internal/app/attachments.go`. They are checked by
//! their content (not just the declared type), stored in the data folder under
//! `attachments/<session>/` (never inside the project) and named randomly. The journal
//! records only the names.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::{Store, StoreError, create_private_dir_all, io_error};
use crate::core::model::random_hex;
use crate::gojson::Value;

/// Go's `maxImages`.
const MAX_IMAGES: usize = 4;
/// Go's `maxImageBytes`.
pub(crate) const MAX_IMAGE_BYTES: usize = 5 << 20;
/// Go's `attachmentsDir`.
const ATTACHMENTS_DIR: &str = "attachments";

/// The supported types and their file extensions (Go's `imageExt`).
const IMAGE_EXT: [(&str, &str); 4] = [
    ("image/png", ".png"),
    ("image/jpeg", ".jpg"),
    ("image/gif", ".gif"),
    ("image/webp", ".webp"),
];

/// One stored image of a prompt (Go's `Attachment`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    /// The file name: 16 hex digits and an extension.
    pub name: String,
    /// Its media type, such as `image/png`.
    pub media_type: &'static str,
    /// Where it is stored.
    pub path: PathBuf,
}

/// The type a declared media type stands for, if supported, with its extension.
fn known_media(media: &str) -> Option<(&'static str, &'static str)> {
    IMAGE_EXT.into_iter().find(|(m, _)| *m == media)
}

/// Go's `attachmentFileName`: `^[0-9a-f]{16}\.(png|jpg|gif|webp)$`.
pub(crate) fn is_attachment_name(name: &[u8]) -> bool {
    let Some((hex, ext)) = name.split_at_checked(16) else {
        return false;
    };
    hex.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && matches!(ext, b".png" | b".jpg" | b".gif" | b".webp")
}

/// Go's `sniffImage`: which supported image format `data` is, or `""`.
pub(crate) fn sniff_image(data: &[u8]) -> &'static str {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        "image/gif"
    } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        "image/webp"
    } else {
        ""
    }
}

/// Go's `base64.StdEncoding.DecodedLen`.
pub(crate) fn decoded_len(n: usize) -> usize {
    n / 4 * 3
}

/// The value of one character of the standard alphabet.
fn sextet(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Skips `\r` and `\n` from `si`, as Go's decoder does around padding.
fn skip_newlines(src: &[u8], mut si: usize) -> usize {
    while si < src.len() && matches!(src[si], b'\r' | b'\n') {
        si += 1;
    }
    si
}

/// Go's `base64.StdEncoding.DecodeString` (its `decodeQuantum`), or `None` where Go
/// returns an error: padding is required, `\r` and `\n` are skipped anywhere, nothing
/// may follow the padding, and the unused low bits of the last character may be set.
pub(crate) fn decode_base64(src: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(decoded_len(src.len()));
    let mut si = 0;
    while si < src.len() {
        let mut quantum = [0_u8; 4];
        let mut len = 4;
        let mut j = 0;
        while j < 4 {
            let Some(&c) = src.get(si) else {
                // Only newlines were left, or a quantum is incomplete.
                return (j == 0).then_some(out);
            };
            si += 1;
            if let Some(v) = sextet(c) {
                quantum[j] = v;
                j += 1;
                continue;
            }
            if matches!(c, b'\r' | b'\n') {
                continue;
            }
            if c != b'=' || j < 2 {
                return None;
            }
            if j == 2 {
                // "==" is expected; the first "=" was read.
                si = skip_newlines(src, si);
                if src.get(si) != Some(&b'=') {
                    return None;
                }
                si += 1;
            }
            if skip_newlines(src, si) < src.len() {
                return None;
            }
            si = src.len();
            len = j;
            break;
        }
        let val = u32::from(quantum[0]) << 18
            | u32::from(quantum[1]) << 12
            | u32::from(quantum[2]) << 6
            | u32::from(quantum[3]);
        let bytes = val.to_be_bytes();
        out.extend_from_slice(&bytes[1..len]);
    }
    Some(out)
}

/// Go's `os.WriteFile(path, data, 0o600)`.
fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(data)
}

/// Go's `os.Lstat(path)` followed by `info.Mode().IsRegular()`. On Windows Go treats
/// every reparse point as irregular except data-deduplicated files; see PORTING.md.
fn is_regular_no_follow(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    meta.file_type().is_file()
}

/// A folder that is not a link, a junction or another reparse point.
pub(crate) fn is_plain_dir(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    meta.file_type().is_dir()
}

impl Store {
    /// Go's `attachmentFolder`.
    pub(super) fn attachment_folder(&self, sid: &str) -> PathBuf {
        self.root.join(ATTACHMENTS_DIR).join(sid)
    }

    /// Whether the `attachments` folder and the session's folder in it are plain
    /// folders, not links or junctions (review L1). Go doesn't check them: its
    /// `os.Lstat` looks only at the file's own name.
    fn attachment_folders_are_plain(&self, sid: &str) -> bool {
        let attachments = self.root.join(ATTACHMENTS_DIR);
        [attachments.join(sid), attachments]
            .iter()
            .all(|dir| is_plain_dir(dir))
    }

    /// Checks and stores the images of a message body (`[{"media_type": ..., "data":
    /// base64}]`), Go's `SaveAttachments`. Nothing is written unless all are valid.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] for an unknown session, [`StoreError::Request`] with Go's
    /// message for a bad list or image, and [`StoreError::Io`] if a file can't be
    /// written (the ones already written are removed).
    pub fn save_attachments(&self, sid: &str, raw: &Value) -> Result<Vec<Attachment>, StoreError> {
        self.session(sid)?;
        let list = match raw {
            Value::Array(list) if list.len() <= MAX_IMAGES => list,
            _ => {
                return Err(StoreError::Request(
                    "images must be a list of up to 4 images",
                ));
            }
        };
        let mut images = Vec::with_capacity(list.len());
        for item in list {
            let obj = match item {
                Value::Object(obj) if obj.len() == 2 => obj,
                _ => {
                    return Err(StoreError::Request(
                        "each image must have exactly media_type and data",
                    ));
                }
            };
            let string = |key: &str| match obj.get(key) {
                Some(Value::String(s)) => s.as_str(),
                _ => "",
            };
            let Some((media, ext)) = known_media(string("media_type")) else {
                return Err(StoreError::Request("images must be PNG, JPEG, GIF or WebP"));
            };
            let encoded = string("data").as_bytes();
            if decoded_len(encoded.len()) > MAX_IMAGE_BYTES + 3 {
                return Err(StoreError::Request("each image must be at most 5 MB"));
            }
            let data =
                decode_base64(encoded).ok_or(StoreError::Request("image data must be base64"))?;
            if data.len() > MAX_IMAGE_BYTES {
                return Err(StoreError::Request("each image must be at most 5 MB"));
            }
            if sniff_image(&data) != media {
                return Err(StoreError::Request(mismatch_message(media)));
            }
            images.push((data, media, ext));
        }
        let folder = self.attachment_folder(sid);
        create_private_dir_all(&folder).map_err(io_error("mkdir", &folder))?;
        let mut saved = Vec::with_capacity(images.len());
        for (data, media, ext) in images {
            let name = format!("{}{ext}", random_hex(8));
            let path = folder.join(&name);
            if let Err(err) = write_private(&path, &data) {
                self.delete_attachments(&saved);
                return Err(io_error("open", &path)(err));
            }
            saved.push(Attachment {
                name,
                media_type: media,
                path,
            });
        }
        Ok(saved)
    }

    /// Removes stored images (used when their message was refused), ignoring errors as
    /// Go's `DeleteAttachments` does.
    pub fn delete_attachments(&self, list: &[Attachment]) {
        for a in list {
            let _ = fs::remove_file(&a.path);
        }
    }

    /// Finds a stored image of a session by name (Go's `AttachmentPath`): the session
    /// must exist, the name must be a plain attachment name, and the file itself must be
    /// a regular file, not a link.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`]: "Unknown session" or "Unknown attachment".
    pub fn attachment_path(
        &self,
        sid: &str,
        name: &[u8],
    ) -> Result<(PathBuf, &'static str), StoreError> {
        self.session(sid)?;
        let unknown = StoreError::NotFound("Unknown attachment");
        if !is_attachment_name(name) {
            return Err(unknown);
        }
        let Ok(name) = std::str::from_utf8(name) else {
            return Err(unknown);
        };
        let path = self.attachment_folder(sid).join(name);
        if !self.attachment_folders_are_plain(sid) || !is_regular_no_follow(&path) {
            return Err(unknown);
        }
        let media = IMAGE_EXT
            .into_iter()
            .find(|(_, ext)| name.ends_with(ext))
            .map(|(m, _)| m)
            .ok_or(unknown)?;
        Ok((path, media))
    }
}

/// Go's `"an image's content does not match its type " + media`, for each type.
fn mismatch_message(media: &str) -> &'static str {
    match media {
        "image/png" => "an image's content does not match its type image/png",
        "image/jpeg" => "an image's content does not match its type image/jpeg",
        "image/gif" => "an image's content does not match its type image/gif",
        _ => "an image's content does not match its type image/webp",
    }
}

#[cfg(test)]
#[path = "attachments_tests.rs"]
mod tests;
