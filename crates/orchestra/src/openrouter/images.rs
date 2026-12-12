//! Images in the OpenRouter conversation (Go: `internal/openrouter/images.go`).
//!
//! History stores references to the files the server saved
//! (`orchestra-attachment:<path>`), not base64, so saved player state stays small. Only
//! the most recent message's images are sent as data URLs; older ones become a short
//! note, so long sessions do not resend every picture on every request.

use crate::players::Image;
use crate::tools::{Arg, Args};

/// The prefix of an image reference (Go: `attachmentPrefix`).
pub(super) const ATTACHMENT_PREFIX: &str = "orchestra-attachment:";

const EARLIER: &str = "[An earlier image was attached here.]";
const MISSING: &str = "[An image the user attached is no longer available.]";

fn text_part(text: &str) -> Arg {
    Arg::Object(Args::from([
        ("type".to_owned(), Arg::String("text".to_owned())),
        ("text".to_owned(), Arg::String(text.to_owned())),
    ]))
}

fn image_part(url: String) -> Arg {
    Arg::Object(Args::from([
        ("type".to_owned(), Arg::String("image_url".to_owned())),
        (
            "image_url".to_owned(),
            Arg::Object(Args::from([("url".to_owned(), Arg::String(url))])),
        ),
    ]))
}

/// Go's `userContent`: the prompt as a plain string without images, or text and
/// `image_url` parts with them.
pub(super) fn user_content(prompt: &str, images: &[Image]) -> Arg {
    if images.is_empty() {
        return Arg::String(prompt.to_owned());
    }
    let mut parts = vec![text_part(prompt)];
    for img in images {
        parts.push(image_part(format!("{ATTACHMENT_PREFIX}{}", img.path)));
    }
    Arg::Array(parts)
}

/// Go's `attachmentPath`: the stored path of an image reference part.
fn attachment_path(part: &Arg) -> Option<&str> {
    let Arg::Object(p) = part else { return None };
    let Some(Arg::Object(img)) = p.get("image_url") else {
        return None;
    };
    let Some(Arg::String(url)) = img.get("url") else {
        return None;
    };
    url.strip_prefix(ATTACHMENT_PREFIX)
}

fn content_parts(message: &Arg) -> Option<&Vec<Arg>> {
    match message {
        Arg::Object(m) => match m.get("content") {
            Some(Arg::Array(parts)) => Some(parts),
            _ => None,
        },
        _ => None,
    }
}

/// Go's `withImageData`: the messages for a request. The latest message with images
/// gets them as data URLs, earlier image references become text notes. The history
/// itself is not changed.
pub(super) fn with_image_data(messages: &[Arg]) -> Vec<Arg> {
    let latest = messages.iter().rposition(|m| {
        content_parts(m).is_some_and(|p| p.iter().any(|x| attachment_path(x).is_some()))
    });
    map_image_parts(messages, |i, path| {
        if Some(i) == latest {
            resolve_image(path)
        } else {
            text_part(EARLIER)
        }
    })
}

/// Go's `withoutImages`: every image reference becomes `[image]`, for text sent to the
/// model such as the summary of older conversation (never local paths).
pub(super) fn without_images(history: &[Args]) -> Vec<Args> {
    let messages: Vec<Arg> = history.iter().cloned().map(Arg::Object).collect();
    map_image_parts(&messages, |_, _| text_part("[image]"))
        .into_iter()
        .map(|m| match m {
            Arg::Object(m) => m,
            // Go: `result[i], _ = m.(map[string]any)`.
            _ => Args::new(),
        })
        .collect()
}

/// Go's `mapImageParts`: copies messages, replacing each image reference part.
fn map_image_parts(messages: &[Arg], mut replace: impl FnMut(usize, &str) -> Arg) -> Vec<Arg> {
    messages
        .iter()
        .enumerate()
        .map(|(i, raw)| {
            let (Arg::Object(m), Some(parts)) = (raw, content_parts(raw)) else {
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

/// Go's `attachmentName`: `^[0-9a-f]{16}\.(png|jpg|gif|webp)$`.
fn attachment_name(name: &str) -> bool {
    let Some((stem, ext)) = name.split_once('.') else {
        return false;
    };
    stem.len() == 16
        && stem
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && matches!(ext, "png" | "jpg" | "gif" | "webp")
}

fn media_type(ext: &str) -> &'static str {
    match ext {
        "png" => "image/png",
        "jpg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => "",
    }
}

/// Go's `resolveImage`: a stored attachment as a data URL part, or a note that it is
/// gone. Only regular files named like attachments, directly inside an
/// `attachments/<session>/` folder, are read.
fn resolve_image(path: &str) -> Arg {
    if !std::path::Path::new(path).is_absolute() {
        return text_part(MISSING);
    }
    let name = go_base(path);
    if !attachment_name(name) || grandparent_name(path) != Some("attachments") {
        return text_part(MISSING);
    }
    match std::fs::symlink_metadata(path) {
        Ok(info) if info.file_type().is_file() => {}
        _ => return text_part(MISSING),
    }
    let Ok(data) = std::fs::read(path) else {
        return text_part(MISSING);
    };
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    image_part(format!(
        "data:{};base64,{}",
        media_type(ext),
        crate::players::base64(&data)
    ))
}

fn is_separator(b: u8) -> bool {
    b == b'/' || (cfg!(windows) && b == b'\\')
}

/// The length of the volume name (Go: `filepath.VolumeName`): none on Unix; on
/// Windows, the prefix Rust's path parser finds (a drive or UNC share).
fn volume_len(path: &str) -> usize {
    #[cfg(windows)]
    {
        use std::path::{Component, Path};
        if let Some(Component::Prefix(p)) = Path::new(path).components().next() {
            return p.as_os_str().len();
        }
    }
    let _ = path;
    0
}

/// Go's `filepath.Base`, for the file name check.
fn go_base(path: &str) -> &str {
    let trimmed = path.trim_end_matches(|c: char| c.is_ascii() && is_separator(c as u8));
    if trimmed.is_empty() {
        return if path.is_empty() { "." } else { &path[..1] };
    }
    let rest = &trimmed[volume_len(trimmed)..];
    match rest.bytes().rposition(is_separator) {
        Some(i) => &rest[i + 1..],
        None => rest,
    }
}

/// Go's `filepath.Base(filepath.Dir(filepath.Dir(path)))` for an absolute path, or
/// `None` where that is a root. `Dir` cleans what it returns, so `..` and `.` in the
/// folder part are resolved lexically, as in Go.
fn grandparent_name(path: &str) -> Option<&str> {
    let rest = &path[volume_len(path)..];
    let last = rest.bytes().rposition(is_separator)?;
    // Go: Clean(rest[:last+1]) of a rooted path: `.` dropped, `..` pops (never past
    // the root).
    let mut elems: Vec<&str> = Vec::new();
    for e in rest[..=last].split(|c: char| c.is_ascii() && is_separator(c as u8)) {
        match e {
            "" | "." => {}
            ".." => {
                elems.pop();
            }
            e => elems.push(e),
        }
    }
    // Dir of that clean folder is its parent; its Base is the element before last.
    let n = elems.len();
    if n < 2 { None } else { Some(elems[n - 2]) }
}

#[cfg(test)]
#[path = "images_tests.rs"]
mod tests;
