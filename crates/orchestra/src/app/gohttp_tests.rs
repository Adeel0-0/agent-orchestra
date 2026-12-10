//! The Go helpers, compared with values printed by Go 1.27.2 (a scratch program, not
//! committed): `url.ParseRequestURI`, `strings.EqualFold` and `hasToken`.

use super::*;

/// What Go's `url.ParseRequestURI` gave for each target: path, raw query and host, or
/// `None` for an error.
#[test]
fn targets_parse_like_go() {
    type Want = Option<(&'static [u8], &'static str, Option<&'static str>)>;
    let cases: &[(&str, Want)] = &[
        ("/api/x", Some((b"/api/x", "", None))),
        ("/a%2Fb?q=1", Some((b"/a/b", "q=1", None))),
        ("/a%zz", None),
        ("/a%4", None),
        ("/a%", None),
        ("*", Some((b"*", "", None))),
        ("", None),
        ("//x/y", Some((b"//x/y", "", None))),
        ("/x?", Some((b"/x", "", None))),
        ("/x??", Some((b"/x", "?", None))),
        (
            "http://127.0.0.1:8/p?q",
            Some((b"/p", "q", Some("127.0.0.1:8"))),
        ),
        ("http://h", Some((b"", "", Some("h")))),
        ("http:x", Some((b"", "", None))),
        ("HTTP://h:1/p", Some((b"/p", "", Some("h:1")))),
        ("http://u@h:1/p", Some((b"/p", "", Some("h:1")))),
        ("http://h:x/p", None),
        ("http://h%41/p", None),
        (":x", None),
        ("/%00%ff", Some((b"/\x00\xff", "", None))),
        ("a/b", None),
        ("http://[::1]:80/p", Some((b"/p", "", Some("[::1]:80")))),
        ("http://h/p#f", Some((b"/p#f", "", Some("h")))),
        ("/p#f", Some((b"/p#f", "", None))),
        ("/a\x01", None),
        ("/a\x7f", None),
    ];
    for (input, want) in cases {
        let got = parse_target(input);
        let want = want.map(|(path, query, host)| Target {
            path: path.to_vec(),
            raw_query: query.to_owned(),
            host: host.map(str::to_owned),
        });
        assert_eq!(got, want, "{input:?}");
    }
}

#[test]
fn equal_fold_matches_go_for_ascii_targets() {
    assert!(equal_fold("webſocket".as_bytes(), "websocket"));
    assert!(equal_fold(b"UPGRADE", "upgrade"));
    assert!(equal_fold("\u{212a}ey".as_bytes(), "key"));
    assert!(!equal_fold(b"upgrade ", "upgrade"));
    assert!(!equal_fold(b"upgrad\xff", "upgrade"));
    assert!(!equal_fold("upgradé".as_bytes(), "upgrade"));
}

#[test]
fn has_token_matches_go() {
    assert!(has_token(b"100-continue", "100-continue"));
    assert!(has_token(b"100-CONTINUE", "100-continue"));
    assert!(has_token(b"x, 100-continue", "100-continue"));
    assert!(has_token(b"100-continue\t,x", "100-continue"));
    assert!(!has_token(b"100-continuex", "100-continue"));
    assert!(!has_token(b"x100-continue", "100-continue"));
    assert!(!has_token(b"", "100-continue"));
}

#[test]
fn trim_helpers_match_go() {
    assert_eq!(go_trim_space(" \u{a0}x\t\u{2028}".as_bytes()), b"x");
    assert_eq!(go_trim_space(b" \xffx "), b"\xffx");
    assert_eq!(trim_ascii(" \t\"x\"\r\n"), "\"x\"");
    assert_eq!(trim_ascii("\u{a0}x"), "\u{a0}x");
}

#[test]
fn header_values_follow_go() {
    let mut h = Headers::default();
    h.add("Origin", "a");
    h.add("origin", "");
    assert_eq!(h.count("ORIGIN"), 2);
    assert_eq!(h.get("Origin"), b"a");
    assert_eq!(h.get("Missing"), b"");
}

/// Go gives a length only to a body that fits its 2048-byte buffer, or one whose
/// handler set `Content-Length`.
#[test]
fn long_bodies_have_an_unknown_length_like_go() {
    use axum::body::HttpBody as _;
    let length = |size: usize, explicit: bool| {
        let mut resp = Response {
            body: Bytes::from(vec![b'x'; size]),
            ..Response::default()
        };
        if explicit {
            resp.set_header("Content-Length", size.to_string());
        }
        resp.into_http().body().size_hint().exact()
    };
    assert_eq!(length(2048, false), Some(2048));
    assert_eq!(length(2049, false), None);
    assert_eq!(length(4096, true), Some(4096));
}
