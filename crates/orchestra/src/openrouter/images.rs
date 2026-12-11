//! Images in the conversation (Go: `internal/openrouter/images.go`).
//!
//! History holds references to the files the server saved
//! (`orchestra-attachment:<path>`), not base64, so saved player state stays small. Only
//! the most recent message's images are sent as data URLs; older ones become a short
//! note, so long sessions do not resend every picture on every request.

use orchestra_platform::gopath::{self, Style};

use super::json::{as_object, obj, s};
use crate::players::Image;
use crate::tools::Arg;

/// The URL prefix of a stored image reference (Go: `attachmentPrefix`).
pub const ATTACHMENT_PREFIX: &str = "orchestra-attachment:";

/// Go's `userContent`: a plain string without images, or text and `image_url` parts.
#[must_use]
pub fn user_content(prompt: &str, images: &[Image]) -> Arg {
    if images.is_empty() {
        return s(prompt);
    }
    let mut parts = vec![obj([("type", s("text")), ("text", s(prompt))])];
    for img in images {
        parts.push(image_ref(&img.path));
    }
    Arg::Array(parts)
}

/// A reference part for a stored image.
#[must_use]
pub fn image_ref(path: &str) -> Arg {
    obj([
        ("type", s("image_url")),
        (
            "image_url",
            obj([("url", s(format!("{ATTACHMENT_PREFIX}{path}")))]),
        ),
    ])
}

/// Go's `attachmentPath`.
fn attachment_path(part: &Arg) -> Option<&str> {
    let image = as_object(as_object(Some(part))?.get("image_url"))?;
    match image.get("url") {
        Some(Arg::String(url)) => url.strip_prefix(ATTACHMENT_PREFIX),
        _ => None,
    }
}

fn text_part(text: &str) -> Arg {
    obj([("type", s("text")), ("text", s(text))])
}

/// Go's `withImageData`: the messages for a request. The latest message with images
/// gets them as data URLs; earlier image references become text notes.
#[must_use]
pub fn with_image_data(messages: &[Arg]) -> Vec<Arg> {
    let latest = messages.iter().rposition(|m| {
        as_object(Some(m))
            .and_then(|m| match m.get("content") {
                Some(Arg::Array(parts)) => Some(parts),
                _ => None,
            })
            .is_some_and(|parts| parts.iter().any(|p| attachment_path(p).is_some()))
    });
    map_image_parts(messages, |index, path| {
        if Some(index) == latest {
            resolve_image(path)
        } else {
            text_part("[An earlier image was attached here.]")
        }
    })
}

/// Go's `withoutImages`: every image reference becomes `[image]`, for text sent to the
/// model such as the summary of older conversation (never local paths).
#[must_use]
pub fn without_images(history: &[Arg]) -> Vec<Arg> {
    map_image_parts(history, |_, _| text_part("[image]"))
}

/// Go's `mapImageParts`: copies messages, replacing each image reference part.
fn map_image_parts(messages: &[Arg], replace: impl Fn(usize, &str) -> Arg) -> Vec<Arg> {
    messages
        .iter()
        .enumerate()
        .map(|(i, raw)| {
            let Arg::Object(m) = raw else {
                return raw.clone();
            };
            let Some(Arg::Array(parts)) = m.get("content") else {
                return raw.clone();
            };
            let resolved = parts
                .iter()
                .map(|part| match attachment_path(part) {
                    Some(path) => replace(i, path),
                    None => part.clone(),
                })
                .collect();
            let mut copied = m.clone();
            copied.insert("content".to_owned(), Arg::Array(resolved));
            Arg::Object(copied)
        })
        .collect()
}

/// Go's `attachmentName`: `^[0-9a-f]{16}\.(png|jpg|gif|webp)$`, with its media type.
fn attachment_media(name: &str) -> Option<&'static str> {
    let (stem, ext) = name.split_once('.')?;
    if stem.len() != 16 || !stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    match ext {
        "png" => Some("image/png"),
        "jpg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// Go's `resolveImage`: a data URL part for a stored attachment, or a note that it is
/// gone. Only regular files named like attachments, directly inside an
/// `attachments/<session>/` folder, are read.
fn resolve_image(path: &str) -> Arg {
    let missing = || text_part("[An image the user attached is no longer available.]");
    let style = Style::NATIVE;
    let Some(media) = attachment_media(&gopath::base(style, path)) else {
        return missing();
    };
    if !gopath::is_abs(style, path)
        || gopath::base(style, &gopath::dir(style, &gopath::dir(style, path))) != "attachments"
    {
        return missing();
    }
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file()) {
        return missing();
    }
    let Ok(data) = std::fs::read(path) else {
        return missing();
    };
    obj([
        ("type", s("image_url")),
        (
            "image_url",
            obj([(
                "url",
                s(format!("data:{media};base64,{}", base64_std(&data))),
            )]),
        ),
    ])
}

/// Go's `base64.StdEncoding.EncodeToString`.
fn base64_std(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "images_tests.rs"]
mod tests;
