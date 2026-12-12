//! Ported from Go `internal/openrouter/images_test.go`.

use std::collections::BTreeMap;

use super::*;
use crate::openrouter::pyjson::py_dumps;
use crate::players::Image;

fn temp_dir() -> std::path::PathBuf {
    let mut rand = [0u8; 8];
    let _ = getrandom::fill(&mut rand);
    let name: String = rand.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("orchestra-images-{name}"));
    std::fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("{err}"));
    dir
}

/// Go's `storedImage`: writes an image where the server stores attachments.
fn stored_image(name: &str) -> String {
    let dir = temp_dir()
        .join("attachments")
        .join("0123456789abcdef0123456789abcdef");
    std::fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("{err}"));
    let path = dir.join(name);
    std::fs::write(&path, b"png-bytes").unwrap_or_else(|err| panic!("{err}"));
    path.to_string_lossy().into_owned()
}

fn obj<const N: usize>(pairs: [(&str, Arg); N]) -> Arg {
    Arg::Object(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn s(v: &str) -> Arg {
    Arg::String(v.to_owned())
}

fn image_ref(path: &str) -> Arg {
    obj([
        ("type", s("image_url")),
        (
            "image_url",
            obj([("url", s(&format!("{ATTACHMENT_PREFIX}{path}")))]),
        ),
    ])
}

fn text_part(t: &str) -> Arg {
    obj([("type", s("text")), ("text", s(t))])
}

fn field<'a>(v: &'a Arg, key: &str) -> &'a Arg {
    match v {
        Arg::Object(m) => m.get(key).unwrap_or(&Arg::Null),
        _ => &Arg::Null,
    }
}

fn index(v: &Arg, i: usize) -> &Arg {
    match v {
        Arg::Array(items) => items.get(i).unwrap_or(&Arg::Null),
        _ => &Arg::Null,
    }
}

#[test]
fn images_stay_references_in_history_and_become_data_urls_in_requests() {
    let path = stored_image("0123456789abcdef.png");
    assert_eq!(user_content("hi", &[]), s("hi"));
    let content = user_content(
        "what is this?",
        &[Image {
            path: path.clone(),
            media_type: "image/png".to_owned(),
        }],
    );
    let history = vec![obj([("role", s("user")), ("content", content.clone())])];
    let saved = py_dumps(&Arg::Array(history.clone()), false);
    assert!(
        saved.contains(ATTACHMENT_PREFIX) && !saved.contains("base64"),
        "history should hold a reference, not data: {saved}"
    );
    let sent = with_image_data(&history);
    let url = field(
        field(index(field(&sent[0], "content"), 1), "image_url"),
        "url",
    );
    assert_eq!(url, &s("data:image/png;base64,cG5nLWJ5dGVz"));
    let kept = field(field(index(&content, 1), "image_url"), "url");
    assert!(
        matches!(kept, Arg::String(u) if u.starts_with(ATTACHMENT_PREFIX)),
        "history was modified"
    );
}

#[test]
fn only_the_latest_images_are_sent_again() {
    let old = stored_image("0000000000000000.png");
    let recent = stored_image("1111111111111111.png");
    let history = vec![
        obj([
            ("role", s("user")),
            (
                "content",
                Arg::Array(vec![text_part("first"), image_ref(&old)]),
            ),
        ]),
        obj([("role", s("assistant")), ("content", s("seen"))]),
        obj([
            ("role", s("user")),
            (
                "content",
                Arg::Array(vec![text_part("second"), image_ref(&recent)]),
            ),
        ]),
        obj([
            ("role", s("tool")),
            ("tool_call_id", s("t")),
            ("content", s("ok")),
        ]),
    ];
    let sent = py_dumps(&Arg::Array(with_image_data(&history)), false);
    assert_eq!(
        sent.matches("data:image/png;base64,").count(),
        1,
        "want exactly the latest image sent, got:\n{sent}"
    );
    assert!(
        sent.contains("earlier image") && !sent.contains(ATTACHMENT_PREFIX),
        "older image not replaced:\n{sent}"
    );
}

#[test]
fn only_stored_attachments_are_ever_read() {
    let dir = temp_dir();
    let secret = dir.join("id_rsa");
    std::fs::write(&secret, b"PRIVATE KEY").unwrap_or_else(|err| panic!("{err}"));
    let elsewhere = dir.join("0123456789abcdef.png"); // right name, wrong folder
    std::fs::write(&elsewhere, b"PRIVATE KEY").unwrap_or_else(|err| panic!("{err}"));
    // Right folder, but reached through `..` or with a trailing separator.
    let attachments = dir.join("attachments").join("s");
    std::fs::create_dir_all(&attachments).unwrap_or_else(|err| panic!("{err}"));
    std::fs::write(attachments.join("0123456789abcdef.png"), b"PRIVATE KEY")
        .unwrap_or_else(|err| panic!("{err}"));
    let sep = std::path::MAIN_SEPARATOR;
    let dotdot = format!(
        "{}{sep}s{sep}..{sep}0123456789abcdef.png",
        dir.join("attachments").display()
    );
    let trailing = format!(
        "{}{sep}",
        attachments.join("0123456789abcdef.png").display()
    );
    let refs = [
        secret.to_string_lossy().into_owned(),
        "relative/0123456789abcdef.png".to_owned(),
        elsewhere.to_string_lossy().into_owned(),
        dotdot,
        trailing,
    ];
    for r in refs {
        let history = vec![obj([("content", Arg::Array(vec![image_ref(&r)]))])];
        let sent = with_image_data(&history);
        let part = index(field(&sent[0], "content"), 0);
        assert!(
            field(part, "type") == &s("text") && !py_dumps(part, false).contains("PRIVATE"),
            "{r} resolved to {part:?}"
        );
    }
}

#[test]
fn a_dotdot_inside_the_session_folder_is_cleaned_like_go() {
    // Go cleans the folder part, so attachments/s/x/../<name> is read as
    // attachments/s/<name>.
    let path = stored_image("0123456789abcdef.png");
    let sep = std::path::MAIN_SEPARATOR;
    let (folder, name) = path.rsplit_once(sep).unwrap_or_else(|| panic!("{path}"));
    std::fs::create_dir_all(format!("{folder}{sep}x")).unwrap_or_else(|err| panic!("{err}"));
    let indirect = format!("{folder}{sep}x{sep}..{sep}{name}");
    let history = vec![obj([("content", Arg::Array(vec![image_ref(&indirect)]))])];
    let sent = with_image_data(&history);
    let part = index(field(&sent[0], "content"), 0);
    assert_eq!(field(part, "type"), &s("image_url"), "{part:?}");
}

#[test]
fn summaries_never_carry_local_image_paths() {
    let path = stored_image("0123456789abcdef.png");
    let older: Vec<Args> = vec![BTreeMap::from([
        ("role".to_owned(), s("user")),
        (
            "content".to_owned(),
            Arg::Array(vec![text_part("look"), image_ref(&path)]),
        ),
    ])];
    let messages: Vec<Arg> = without_images(&older)
        .into_iter()
        .map(Arg::Object)
        .collect();
    let text = py_dumps(&Arg::Array(messages), false);
    assert!(
        !text.contains(&path) && !text.contains(ATTACHMENT_PREFIX) && text.contains("[image]"),
        "summary input: {text}"
    );
}

#[cfg(unix)]
#[test]
fn folder_names_match_go_filepath() {
    // Measured with Go 1.27.2: Base(path) and Base(Dir(Dir(path))); "/" is None here.
    let cases = [
        ("/t/attachments/s/../0123456789abcdef.png", Some("t")),
        ("/t/attachments/s/0123456789abcdef.png/", Some("s")),
        (
            "/t/attachments/s/x/../0123456789abcdef.png",
            Some("attachments"),
        ),
        ("/attachments/0123456789abcdef.png", None),
        ("/0123456789abcdef.png", None),
        (
            "/t/./attachments//s/./0123456789abcdef.png",
            Some("attachments"),
        ),
        (
            "/../attachments/s/0123456789abcdef.png",
            Some("attachments"),
        ),
    ];
    for (path, want) in cases {
        assert_eq!(go_base(path), "0123456789abcdef.png", "{path}");
        assert_eq!(grandparent_name(path), want, "{path}");
    }
}
