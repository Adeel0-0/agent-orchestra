//! Go: `internal/openrouter/images_test.go`.

use super::*;
use crate::openrouter::json::py_dumps;

struct Stored {
    _dir: crate::players::tests::TempDir,
    path: String,
}

/// Go: `storedImage`, an image where the server stores attachments.
fn stored_image(name: &str) -> Stored {
    let dir = crate::players::tests::TempDir::new("openrouter");
    let folder = dir
        .0
        .join("attachments")
        .join("0123456789abcdef0123456789abcdef");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join(name);
    std::fs::write(&path, b"png-bytes").unwrap();
    Stored {
        _dir: dir,
        path: path.to_string_lossy().into_owned(),
    }
}

fn user(content: Arg) -> Arg {
    obj([("role", s("user")), ("content", content)])
}

fn url_of(part: &Arg) -> String {
    let image = as_object(as_object(Some(part)).unwrap().get("image_url")).unwrap();
    match image.get("url") {
        Some(Arg::String(url)) => url.clone(),
        other => panic!("url {other:?}"),
    }
}

fn parts_of(message: &Arg) -> Vec<Arg> {
    match as_object(Some(message)).unwrap().get("content") {
        Some(Arg::Array(parts)) => parts.clone(),
        other => panic!("content {other:?}"),
    }
}

/// Go: TestImagesStayReferencesInHistoryAndBecomeDataURLsInRequests.
#[test]
fn images_stay_references_in_history_and_become_data_urls_in_requests() {
    let image = stored_image("0123456789abcdef.png");
    assert_eq!(user_content("hi", &[]), s("hi"));
    let content = user_content(
        "what is this?",
        &[Image {
            path: image.path.clone(),
            media_type: "image/png".to_owned(),
        }],
    );
    let history = vec![user(content.clone())];
    let saved = py_dumps(&Arg::Array(history.clone()), false);
    assert!(
        saved.contains(ATTACHMENT_PREFIX) && !saved.contains("base64"),
        "{saved}"
    );
    let sent = with_image_data(&history);
    assert_eq!(
        url_of(&parts_of(&sent[0])[1]),
        "data:image/png;base64,cG5nLWJ5dGVz"
    );
    let Arg::Array(parts) = &content else {
        panic!("content {content:?}");
    };
    assert!(
        url_of(&parts[1]).starts_with(ATTACHMENT_PREFIX),
        "history was modified"
    );
}

/// Go: TestOnlyTheLatestImagesAreSentAgain.
#[test]
fn only_the_latest_images_are_sent_again() {
    let old = stored_image("0000000000000000.png");
    let recent = stored_image("1111111111111111.png");
    let history = vec![
        user(Arg::Array(vec![
            obj([("type", s("text")), ("text", s("first"))]),
            image_ref(&old.path),
        ])),
        obj([("role", s("assistant")), ("content", s("seen"))]),
        user(Arg::Array(vec![
            obj([("type", s("text")), ("text", s("second"))]),
            image_ref(&recent.path),
        ])),
        obj([
            ("role", s("tool")),
            ("tool_call_id", s("t")),
            ("content", s("ok")),
        ]),
    ];
    let sent = py_dumps(&Arg::Array(with_image_data(&history)), false);
    assert_eq!(sent.matches("data:image/png;base64,").count(), 1, "{sent}");
    assert!(
        sent.contains("earlier image") && !sent.contains(ATTACHMENT_PREFIX),
        "{sent}"
    );
}

/// Go: TestOnlyStoredAttachmentsAreEverRead, plus a path that leaves and re-enters the
/// session folder with `..`, which Go reads after cleaning the folder.
#[test]
fn only_stored_attachments_are_ever_read() {
    let dir = crate::players::tests::TempDir::new("openrouter");
    let secret = dir.0.join("id_rsa");
    std::fs::write(&secret, b"PRIVATE KEY").unwrap();
    let elsewhere = dir.0.join("0123456789abcdef.png"); // right name, wrong folder
    std::fs::write(&elsewhere, b"PRIVATE KEY").unwrap();
    for reference in [
        secret.to_string_lossy().into_owned(),
        "relative/0123456789abcdef.png".to_owned(),
        elsewhere.to_string_lossy().into_owned(),
    ] {
        let history = vec![user(Arg::Array(vec![image_ref(&reference)]))];
        let part = parts_of(&with_image_data(&history)[0])[0].clone();
        let text = py_dumps(&part, false);
        assert!(
            as_object(Some(&part)).unwrap().get("type") == Some(&s("text"))
                && !text.contains("PRIVATE"),
            "{reference} resolved to {text}"
        );
    }
    let image = stored_image("0123456789abcdef.png");
    let folder = std::path::Path::new(&image.path).parent().unwrap();
    let session = folder.file_name().unwrap().to_string_lossy();
    let detour = folder
        .join("..")
        .join(&*session)
        .join("0123456789abcdef.png");
    let history = vec![user(Arg::Array(vec![image_ref(&detour.to_string_lossy())]))];
    let part = parts_of(&with_image_data(&history)[0])[0].clone();
    assert_eq!(url_of(&part), "data:image/png;base64,cG5nLWJ5dGVz");
}

/// Go: TestSummariesNeverCarryLocalImagePaths.
#[test]
fn summaries_never_carry_local_image_paths() {
    let image = stored_image("0123456789abcdef.png");
    let older = vec![user(Arg::Array(vec![
        obj([("type", s("text")), ("text", s("look"))]),
        image_ref(&image.path),
    ]))];
    let text = py_dumps(&Arg::Array(without_images(&older)), false);
    assert!(
        !text.contains(&image.path)
            && !text.contains(ATTACHMENT_PREFIX)
            && text.contains("[image]"),
        "{text}"
    );
}

#[test]
fn base64_matches_go() {
    for (input, want) in [
        (&b""[..], ""),
        (b"f", "Zg=="),
        (b"fo", "Zm8="),
        (b"foo", "Zm9v"),
        (b"foob", "Zm9vYg=="),
        (b"\xff\xfe\xfd", "//79"),
    ] {
        assert_eq!(base64_std(input), want);
    }
}
