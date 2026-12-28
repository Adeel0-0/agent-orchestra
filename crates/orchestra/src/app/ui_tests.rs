//! Nonces and UI files, from Go's `internal/app/ui.go` and `ui_test.go`.

use super::*;

/// Go: TestUIBootstrapNoncesAreBoundedAndOldestIsEvicted.
#[test]
fn bootstrap_nonces_are_bounded_and_oldest_is_evicted() {
    let b = BootstrapTokens::new();
    let first = b.issue(BOOTSTRAP_TTL).unwrap();
    for _ in 0..MAX_BOOTSTRAP_NONCES {
        b.issue(BOOTSTRAP_TTL).unwrap();
    }
    assert!(!b.consume(Some(&Value::String(first))));
    assert_eq!(b.len(), MAX_BOOTSTRAP_NONCES);
    let long = b.issue(Duration::from_secs(3600)).unwrap();
    let exp = b.expiry(&long).unwrap();
    assert!(exp <= Instant::now() + BOOTSTRAP_TTL);
}

#[test]
fn nonces_are_43_url_safe_characters_and_single_use() {
    let b = BootstrapTokens::new();
    let nonce = b.issue(BOOTSTRAP_TTL).unwrap();
    assert_eq!(nonce.len(), 43);
    assert!(
        nonce
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    );
    assert!(b.consume(Some(&Value::String(nonce.clone()))));
    assert!(!b.consume(Some(&Value::String(nonce))));
    assert!(!b.consume(None));
    assert!(!b.consume(Some(&Value::Null)));
}

#[test]
fn base64_matches_go_raw_url_encoding() {
    assert_eq!(base64_url(b""), "");
    assert_eq!(base64_url(b"f"), "Zg");
    assert_eq!(base64_url(b"fo"), "Zm8");
    assert_eq!(base64_url(b"foo"), "Zm9v");
    assert_eq!(base64_url(&[0xfb, 0xff, 0xbf]), "-_-_");
}

#[test]
fn content_types_follow_go_web_types() {
    assert_eq!(
        content_type(b"assets/a.JS"),
        "text/javascript; charset=utf-8"
    );
    assert_eq!(content_type(b"index.html"), "text/html; charset=utf-8");
    assert_eq!(content_type(b"assets/x.woff2"), "font/woff2");
    assert_eq!(content_type(b"assets.d/noext"), "application/octet-stream");
}

/// Go falls back to the system's MIME table for other extensions; the Rust port
/// doesn't, so every embedded file must have a type from Go's own table.
#[test]
fn every_embedded_file_has_a_known_type() {
    let web = Web::embedded();
    web.check().unwrap();
    for name in web.names() {
        let ext = extension(name.as_bytes()).to_ascii_lowercase();
        assert!(
            WEB_TYPES
                .iter()
                .any(|(e, _)| e.as_bytes() == ext.as_slice()),
            "{name} has no type in Go's webTypes"
        );
    }
}

/// Go: `TestBuiltUIIsEmbeddedWithEveryAssetItLoads`. A page built into the program without one
/// of its files would stay empty.
#[test]
fn the_built_in_page_has_every_file_it_loads() {
    let web = Web::embedded();
    let index = String::from_utf8(web.file(b"index.html").unwrap().to_vec()).unwrap();
    assert!(index.contains("id=\"root\""));
    let loads: Vec<&str> = ["src=\"/assets/", "href=\"/assets/"]
        .iter()
        .flat_map(|start| index.split(start).skip(1))
        .map(|rest| rest.split('"').next().unwrap())
        .collect();
    assert!(loads.iter().any(|name| name.ends_with(".js")), "{index}");
    for name in loads {
        assert!(
            web.file(format!("assets/{name}").as_bytes()).is_some(),
            "{name}"
        );
    }
}

/// Go: TestUIMissingAssetsAreRefused (`checkWebAssets`).
#[test]
fn check_needs_index_and_assets() {
    let file = |name: &str| (name.to_owned(), Cow::Borrowed(b"x".as_slice()));
    assert_eq!(
        Web::from_files([file("index.html")]).check(),
        Err(UiAssetsMissing)
    );
    assert_eq!(
        Web::from_files([file("assets/a.js")]).check(),
        Err(UiAssetsMissing)
    );
    assert!(
        Web::from_files([file("index.html"), file("assets/a.js")])
            .check()
            .is_ok()
    );
}
