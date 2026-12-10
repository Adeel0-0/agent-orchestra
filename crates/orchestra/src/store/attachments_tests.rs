//! Each test names the Go test in `internal/app` it matches; the others check Go's
//! rules (`encoding/base64` `StdEncoding`, `os.Lstat`) measured with Go 1.27.2.

use std::path::Path;

use super::*;
use crate::gojson::Value;
use crate::store::projects::tests::{Layout, text};

/// A 1x1 PNG (Go's `testPNG`).
const TEST_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

fn png_bytes() -> Vec<u8> {
    decode_base64(TEST_PNG.as_bytes()).unwrap()
}

/// Standard base64, as Go's `base64.StdEncoding.EncodeToString`.
fn encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn image(media: &str, data: &str) -> Value {
    Value::Object(
        [("media_type", text(media)), ("data", text(data))]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect(),
    )
}

fn png_input() -> Value {
    image("image/png", TEST_PNG)
}

fn request_error<T: std::fmt::Debug>(result: Result<T, StoreError>) -> &'static str {
    match result {
        Err(StoreError::Request(msg)) => msg,
        other => panic!("want a request error, got {other:?}"),
    }
}

fn not_found<T: std::fmt::Debug>(result: Result<T, StoreError>) -> &'static str {
    match result {
        Err(StoreError::NotFound(msg)) => msg,
        other => panic!("want not found, got {other:?}"),
    }
}

fn session(f: &mut Layout) -> String {
    let pid = f.add_project().id;
    f.session(&pid, "codex", &Value::Null).id
}

/// Go: `TestAttachmentsAreCheckedStoredAndServedByName` (the store part; the route is
/// in `app::data::tests`).
#[test]
fn attachments_are_checked_stored_and_served_by_name() {
    let mut f = Layout::new("attach-store");
    let sid = session(&mut f);
    let saved = f
        .store()
        .save_attachments(&sid, &Value::Array(vec![png_input()]))
        .unwrap();
    assert_eq!(saved.len(), 1);
    let a = &saved[0];
    assert!(is_attachment_name(a.name.as_bytes()), "{}", a.name);
    assert_eq!(a.media_type, "image/png");
    assert_eq!(
        a.path.parent(),
        Some(f.data.join("attachments").join(&sid).as_path())
    );
    assert!(!a.path.starts_with(&f.project));
    assert_eq!(fs::read(&a.path).unwrap(), png_bytes());
    let (path, media) = f.store().attachment_path(&sid, a.name.as_bytes()).unwrap();
    assert_eq!((path.as_path(), media), (a.path.as_path(), "image/png"));
    let pid = f.store().session(&sid).unwrap().project_id;
    let other = f.session(&pid, "codex", &Value::Null).id;
    let exe = a.name.replace(".png", ".exe");
    let traversal = format!("../{}", a.name);
    for (sid, name) in [
        (sid.as_str(), traversal.as_str()),
        (sid.as_str(), "x.png"),
        (other.as_str(), a.name.as_str()),
        (sid.as_str(), exe.as_str()),
    ] {
        assert_eq!(
            not_found(f.store().attachment_path(sid, name.as_bytes())),
            "Unknown attachment"
        );
    }
    assert_eq!(
        not_found(f.store().attachment_path("missing", a.name.as_bytes())),
        "Unknown session"
    );
}

/// Go: `TestAttachmentsRejectWrongTypesSizesAndCounts`.
#[test]
fn attachments_reject_wrong_types_sizes_and_counts() {
    let mut f = Layout::new("attach-reject");
    let sid = session(&mut f);
    let png = png_bytes();
    let mut large = png.clone();
    large.extend(std::iter::repeat_n(0, MAX_IMAGE_BYTES));
    let mut unknown_field = png_input().into_object().unwrap();
    unknown_field.insert("path".to_owned(), text("/etc/passwd"));
    let cases = [
        (
            "not a list",
            text("x"),
            "images must be a list of up to 4 images",
        ),
        (
            "too many",
            Value::Array(vec![png_input(); 5]),
            "images must be a list of up to 4 images",
        ),
        (
            "html as png",
            Value::Array(vec![image(
                "image/png",
                &encode(b"<script>alert(1)</script>"),
            )]),
            "an image's content does not match its type image/png",
        ),
        (
            "png as jpeg",
            Value::Array(vec![image("image/jpeg", &encode(&png))]),
            "an image's content does not match its type image/jpeg",
        ),
        (
            "svg",
            Value::Array(vec![image("image/svg+xml", &encode(b"<svg/>"))]),
            "images must be PNG, JPEG, GIF or WebP",
        ),
        (
            "bad base64",
            Value::Array(vec![image("image/png", "%%%")]),
            "image data must be base64",
        ),
        (
            "too large",
            Value::Array(vec![image("image/png", &encode(&large))]),
            "each image must be at most 5 MB",
        ),
        (
            "unknown fields",
            Value::Array(vec![Value::Object(unknown_field)]),
            "each image must have exactly media_type and data",
        ),
    ];
    for (name, input, want) in &cases {
        assert_eq!(
            request_error(f.store().save_attachments(&sid, input)),
            *want,
            "{name}"
        );
    }
    let folder = f.data.join("attachments").join(&sid);
    let left = fs::read_dir(&folder).map_or(0, Iterator::count);
    assert_eq!(left, 0, "rejected images left files");
}

/// The other checks, in Go's order: one bad image stores none of the others.
#[test]
fn one_bad_image_stores_nothing() {
    let mut f = Layout::new("attach-order");
    let sid = session(&mut f);
    let list = Value::Array(vec![png_input(), image("image/gif", TEST_PNG)]);
    assert_eq!(
        request_error(f.store().save_attachments(&sid, &list)),
        "an image's content does not match its type image/gif"
    );
    assert!(!f.data.join("attachments").join(&sid).exists());
    // Two fields with other names: the media type reads as "".
    let odd = Value::Object(
        [("a", text("image/png")), ("b", text(TEST_PNG))]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect(),
    );
    assert_eq!(
        request_error(f.store().save_attachments(&sid, &Value::Array(vec![odd]))),
        "images must be PNG, JPEG, GIF or WebP"
    );
    // A data value that isn't a string reads as "": no bytes, so no PNG.
    let number = Value::Object(
        [
            ("media_type", text("image/png")),
            ("data", Value::Number(1.0)),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect(),
    );
    assert_eq!(
        request_error(
            f.store()
                .save_attachments(&sid, &Value::Array(vec![number]))
        ),
        "an image's content does not match its type image/png"
    );
    assert_eq!(
        not_found(f.store().save_attachments("missing", &Value::Array(vec![]))),
        "Unknown session"
    );
    let empty = f
        .store()
        .save_attachments(&sid, &Value::Array(vec![]))
        .unwrap();
    assert!(empty.is_empty());
    let saved = f
        .store()
        .save_attachments(&sid, &Value::Array(vec![png_input(), png_input()]))
        .unwrap();
    assert_ne!(saved[0].name, saved[1].name);
    f.store().delete_attachments(&saved);
    assert!(!saved[0].path.exists() && !saved[1].path.exists());
}

/// Go's `StdEncoding.DecodeString`: padding is required, `\r` and `\n` are skipped
/// anywhere, and unused low bits may be set.
#[test]
fn base64_is_decoded_like_go() {
    assert_eq!(decode_base64(b"").unwrap(), b"");
    assert_eq!(decode_base64(b"aGk=").unwrap(), b"hi");
    assert_eq!(decode_base64(b"aG\r\nk=\n").unwrap(), b"hi");
    assert_eq!(decode_base64(b"aGl=").unwrap(), b"hi", "low bits set");
    assert_eq!(decode_base64(b"YQ=\n=").unwrap(), b"a");
    for bad in [
        &b"aGk"[..],
        b"aGk==",
        b"a===",
        b"aGk=x",
        b"aGk=aGk=",
        b"a",
        b"aG k=",
        b"=aGk",
    ] {
        assert!(
            decode_base64(bad).is_none(),
            "{:?}",
            String::from_utf8_lossy(bad)
        );
    }
    assert_eq!(decoded_len(8), 6);
    assert_eq!(decoded_len(7), 3);
}

#[test]
fn images_are_sniffed_like_go() {
    assert_eq!(sniff_image(&png_bytes()), "image/png");
    assert_eq!(sniff_image(b"\xff\xd8\xffrest"), "image/jpeg");
    assert_eq!(sniff_image(b"GIF87a"), "image/gif");
    assert_eq!(sniff_image(b"GIF89a"), "image/gif");
    assert_eq!(sniff_image(b"RIFF0000WEBP"), "image/webp");
    assert_eq!(sniff_image(b"RIFF0000WEB"), "");
    assert_eq!(sniff_image(b"GIF88a"), "");
}

/// Names are 16 lowercase hex digits and a known extension; nothing else, and never a
/// path, can name a file.
#[test]
fn only_plain_names_are_attachments() {
    for good in [
        "0123456789abcdef.png",
        "0123456789abcdef.jpg",
        "0123456789abcdef.gif",
        "0123456789abcdef.webp",
    ] {
        assert!(is_attachment_name(good.as_bytes()), "{good}");
    }
    let bad: [&[u8]; 14] = [
        b"0123456789ABCDEF.png",
        b"0123456789abcde.png",
        b"0123456789abcdef0.png",
        b"0123456789abcdef.jpeg",
        b"0123456789abcdef.png\n",
        b"0123456789abcdef.png\0",
        b"../0123456789abcdef.png",
        b"..\\0123456789abcdef.png",
        b"/0123456789abcdef.png",
        b"C:0123456789abcdef.png",
        b"C:\\x\\0123456789abcdef.png",
        b"\\\\srv\\share\\0123456789abcdef.png",
        b"0123456789abcdef.png:stream",
        b"..",
    ];
    for name in bad {
        assert!(
            !is_attachment_name(name),
            "{}",
            String::from_utf8_lossy(name)
        );
    }
}

/// `os.Lstat` must find a regular file at the name itself: a folder, a link or (on
/// Windows) a junction is unknown, while links above it are followed, as in Go.
#[test]
fn only_regular_files_are_served() {
    let mut f = Layout::new("attach-lstat");
    let sid = session(&mut f);
    let folder = f.data.join("attachments").join(&sid);
    fs::create_dir_all(&folder).unwrap();
    let dir_name = "00000000000000aa.png";
    fs::create_dir(folder.join(dir_name)).unwrap();
    assert_eq!(
        not_found(f.store().attachment_path(&sid, dir_name.as_bytes())),
        "Unknown attachment"
    );
    let outside = f.root.join("outside.png");
    fs::write(&outside, png_bytes()).unwrap();
    let link_name = "00000000000000bb.png";
    if plant_file_link(&outside, &folder.join(link_name)) {
        assert_eq!(
            not_found(f.store().attachment_path(&sid, link_name.as_bytes())),
            "Unknown attachment"
        );
    }
    #[cfg(windows)]
    {
        let junction = "00000000000000cc.png";
        let made = std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(folder.join(junction))
            .arg(&f.root)
            .output()
            .is_ok_and(|out| out.status.success());
        assert!(made, "mklink /J failed");
        assert_eq!(
            not_found(f.store().attachment_path(&sid, junction.as_bytes())),
            "Unknown attachment"
        );
    }
    let real = "00000000000000dd.gif";
    fs::write(folder.join(real), b"GIF89a").unwrap();
    let (path, media) = f.store().attachment_path(&sid, real.as_bytes()).unwrap();
    assert_eq!((path, media), (folder.join(real), "image/gif"));
}

/// Review L1: the `attachments` folder and the session's folder in it must not be
/// links or junctions either, so an attachment can't be read from elsewhere through
/// them. Go follows them (`os.Lstat` checks only the last part); see
/// `docs/rust/PORTING.md`.
#[test]
fn attachment_folders_are_not_links() {
    let mut f = Layout::new("attach-folder-link");
    let sid = session(&mut f);
    let real = "00000000000000dd.gif";
    let outside = f.root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join(real), b"GIF89a").unwrap();
    let attachments = f.data.join("attachments");
    fs::create_dir_all(&attachments).unwrap();
    // The session's folder is a link to `outside`.
    assert!(plant_dir_link(&outside, &attachments.join(&sid)));
    assert_eq!(
        not_found(f.store().attachment_path(&sid, real.as_bytes())),
        "Unknown attachment"
    );
    // The attachments folder is a link to a folder holding the session's folder.
    #[cfg(unix)]
    fs::remove_file(attachments.join(&sid)).unwrap();
    #[cfg(windows)]
    fs::remove_dir(attachments.join(&sid)).unwrap();
    fs::remove_dir(&attachments).unwrap();
    let elsewhere = f.root.join("elsewhere");
    fs::create_dir_all(elsewhere.join(&sid)).unwrap();
    fs::write(elsewhere.join(&sid).join(real), b"GIF89a").unwrap();
    assert!(plant_dir_link(&elsewhere, &attachments));
    assert_eq!(
        not_found(f.store().attachment_path(&sid, real.as_bytes())),
        "Unknown attachment"
    );
}

/// A link to a folder: a symlink on Linux and macOS, a junction (no privilege needed)
/// on Windows.
fn plant_dir_link(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link).is_ok();
    #[cfg(windows)]
    return std::process::Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .is_ok_and(|out| out.status.success());
}

fn plant_file_link(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(target, link);
    if made.is_err() {
        eprintln!("skipped the link case: creating symlinks needs a privilege here");
    }
    made.is_ok()
}
