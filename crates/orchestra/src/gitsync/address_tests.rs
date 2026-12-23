//! Each test names the Go test in `internal/gitsync` (`route_test.go`) it matches.

use std::collections::HashMap;

use super::*;
use crate::gitsync::Route;

/// Splits what a shown address ends in when something was left out of it.
fn split_hidden(shown: &str) -> (&str, bool) {
    let hidden = shown
        .strip_suffix(')')
        .and_then(|s| s.rsplit_once(" (part hidden, see git remote -v: "))
        .filter(|(_, hash)| hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()));
    hidden.map_or((shown, false), |(text, _)| (text, true))
}

/// Go: `TestAnAddressIsShownWithItsServerOrNotAtAll`.
#[test]
fn an_address_is_shown_with_its_server_or_not_at_all() {
    let long = "a".repeat(101);
    let long_user = format!("ssh://{long}@h.invalid/x");
    let long_host = format!("https://{long}.invalid/x");
    // A "+" at the end: something is hidden.
    let cases = [
        (long_user.as_str(), "an unusual ssh address+"),
        (&long_host, "an unusual https address+"),
        ("https://github.com/me/x.git", "https://github.com/me/x.git"),
        ("https://github.com", "https://github.com"),
        ("https://host.invalid:8443/x", "https://host.invalid:8443/x"),
        ("https://[::1]:8443/x.git", "https://[::1]:8443/x.git"),
        (
            "https://token@github.com/me/x.git",
            "https://github.com/me/x.git",
        ),
        (
            "https://me:secret@github.com/me/x.git",
            "https://github.com/me/x.git",
        ),
        (
            "https://me:secret2@github.com/me/x.git",
            "https://github.com/me/x.git",
        ),
        (
            "https://me:se@cret@github.com/me/x.git",
            "https://github.com/me/x.git",
        ),
        (
            "https://me%40x.invalid:secret@h.invalid/x",
            "https://h.invalid/x",
        ),
        (
            "HTTPS://me:secret@github.com/me/x.git",
            "HTTPS://github.com/me/x.git",
        ),
        (
            "https://github.com@evil.invalid/me/x.git",
            "https://evil.invalid/me/x.git",
        ),
        (
            "https://host.invalid/x.git?token=secret",
            "https://host.invalid/x.git?...+",
        ),
        (
            "ssh://git@host.invalid/~/x.git",
            "ssh://git@host.invalid/~/x.git",
        ),
        (
            "ssh://git@host.invalid:29418/x.git",
            "ssh://git@host.invalid:29418/x.git",
        ),
        (
            "ssh://git:secret@host.invalid/x.git",
            "ssh://git@host.invalid/x.git+",
        ),
        ("git@github.com:me/x.git", "git@github.com:me/x.git"),
        ("github.com:me/x.git", "github.com:me/x.git"),
        (r"C:\Users\me\C#\x.git", r"C:\Users\me\C#\x.git"),
        ("file:///D:/C#/x.git", "file:///D:/C#/x.git"),
        ("/srv/a@b#c:d/x.git", "/srv/a@b#c:d/x.git"),
        ("../x.git", "../x.git"),
        ("//server/share/x.git", "//server/share/x.git"),
        ("", ""),
        (
            "http://evil.invalid:1#@trusted.invalid/x",
            "an unusual http address+",
        ),
        (
            "http://evil.invalid:1?@trusted.invalid/x",
            "an unusual http address+",
        ),
        (
            r"http://evil.invalid\@trusted.invalid/x",
            "an unusual http address+",
        ),
        ("http://evil%2einvalid/x", "an unusual http address+"),
        (
            "https://me:se/cret@github.com/x",
            "an unusual https address+",
        ),
        (
            "ssh://trusted.invalid#@evil.invalid/x",
            "an unusual ssh address+",
        ),
        (
            "ssh://trusted.invalid#@evil2.invalid/x",
            "an unusual ssh address+",
        ),
        (
            "ssh://trusted.invalid?@evil.invalid/x",
            "an unusual ssh address+",
        ),
        (
            "ssh://evil.invalid%2F@trusted.invalid/x",
            "an unusual ssh address+",
        ),
        (
            "ssh://evil.invalid:1%2F@trusted.invalid/x",
            "an unusual ssh address+",
        ),
        (
            "ssh://git:secret@trusted.invalid@h.invalid",
            "an unusual ssh address+",
        ),
        ("trusted.invalid#@evil.invalid:x", "an unusual ssh address+"),
        ("a b@evil.invalid:x", "an unusual ssh address+"),
        (
            "oauth2:secret@gitlab.invalid/o/x.git",
            "an unusual ssh address+",
        ),
        ("https:/me:secret@h.invalid/x", "an unusual ssh address+"),
        (
            "evil.invalid:git@github.com:me/x",
            "an unusual ssh address+",
        ),
        (r"D:\work@home\x.git", r"D:\work@home\x.git"),
        (" https://github.com/me/x.git", "an unusual ssh address+"),
        ("ext::sh -c 'secret' %S x", "an unusual ext address+"),
    ];
    let mut seen = HashMap::new();
    for (address, want) in cases {
        let clean = clean_address(address);
        let got = shown(&clean);
        let (text, hidden) = match want.strip_suffix('+') {
            Some(text) => (text, true),
            None => (want, false),
        };
        if let Some(other) = seen.insert(clean, address) {
            assert!(!hidden, "{address:?} and {other:?} cannot be told apart");
        }
        assert_eq!(split_hidden(&got), (text, hidden), "{address:?}");
        assert!(!got.contains("secret"), "{address:?}: {got:?}");
    }
    // The same place with another user or token is no other place.
    assert_eq!(
        clean_address("https://me:one@github.com/me/x.git"),
        clean_address("https://github.com/me/x.git")
    );
    assert_ne!(
        clean_addresses(" https://one.invalid/x \n"),
        "https://one.invalid/x"
    );
    assert_eq!(
        shown("https://one.invalid/x "),
        "\"https://one.invalid/x \""
    );
    assert_eq!(
        clean_addresses("https://one.invalid/x\r\nhttps://two.invalid/x\n"),
        "https://one.invalid/x\nhttps://two.invalid/x"
    );
}

/// The fingerprint is Go's, so that both programs read one `push-addresses.json`. Printed by
/// Go's `CleanAddress`.
#[test]
fn a_hidden_address_has_gos_fingerprint() {
    assert_eq!(
        clean_address("https://host.invalid/x.git?token=secret"),
        "https://host.invalid/x.git?...\0d926917388b9a52f"
    );
}

/// Go: `TestShownSpellsOutWhatMisleads`.
#[test]
fn shown_spells_out_what_misleads() {
    for (input, want) in [
        ("https://a.invalid/x", "https://a.invalid/x"),
        ("one\ntwo", r"one\u000atwo"),
        // Reverses the text after it.
        (
            "https://a.invalid/\u{202e}git.x",
            r"https://a.invalid/\u202egit.x",
        ),
        // A Cyrillic i.
        ("https://a.invalid/g\u{456}t", r"https://a.invalid/g\u0456t"),
        (
            "https://a.invalid/\u{200b}\x1b[2Jx",
            r"https://a.invalid/\u200b\u001b[2Jx",
        ),
        (
            "https://a.invalid/\u{fffd}/x",
            r"https://a.invalid/\ufffd/x",
        ),
    ] {
        assert_eq!(shown(input), want);
    }
    // However long the rest is, the server is there.
    let server = format!("ssh://{}@{}.invalid:65535/", "u".repeat(64), "h".repeat(92));
    let long = shown(&clean_address(&format!("{server}{}/end", "a".repeat(5000))));
    assert!(
        long.len() <= MAX_SHOWN + 10 && long.starts_with(&server) && long.ends_with("/end"),
        "{long:?}"
    );
    // What is new comes first, so that it cannot hide at the end of a long list.
    let many = "https://known.invalid/x\n".repeat(MAX_LISTED + 3);
    let route = |push: String| Route {
        push,
        ..Route::default()
    };
    let now = route(format!("{many}https://new.invalid/x"));
    let got = now.changes(&route(many.trim_end().to_owned()));
    assert!(
        got.starts_with("pushes to https://new.invalid/x, https://known.invalid/x")
            && got.contains(" and 4 more"),
        "{got:?}"
    );
    assert_eq!(places(""), "nowhere");
    assert!(list(&vec![""; MAX_LISTED + 3]).ends_with(" and 3 more"));
}

/// Go: `TestHideCredentialsInMessages`. Git repeats addresses in its messages, with all that
/// is in them.
#[test]
fn hide_credentials_in_messages() {
    for (input, want) in [
        ("nothing to hide", "nothing to hide"),
        (
            "fatal: unable to access 'https://me:secret@h.invalid/x.git/': no",
            "fatal: unable to access 'https://h.invalid/x.git/': no",
        ),
        (
            "unable to access 'https://h.invalid/x.git?token=secret/': no",
            "unable to access 'https://h.invalid/x.git?...': no",
        ),
        (
            "see https://docs.invalid/page#section for help",
            "see https://docs.invalid/page#section for help",
        ),
        (
            "https://a:secret@one.invalid/x and ssh://b:se@cret@two.invalid/y",
            "https://one.invalid/x and ssh://two.invalid/y",
        ),
        // Printed by Go: an address inside another.
        ("ssh://a://me:secret@h", "ssh://a://h"),
        ("a://://b://u@@c", "a://://b://c"),
    ] {
        assert_eq!(hide_credentials(input), want);
    }
}

/// Go's RE2 is linear; so is this, whatever git prints (up to 64 KiB of one line).
#[test]
fn hiding_credentials_is_linear() {
    let started = std::time::Instant::now();
    for piece in ["a", "a://", "a://b", "a:", "a://?", "a://b?'", "é"] {
        let text = piece.repeat(256 * 1024 / piece.len());
        assert!(hide_credentials(&text).len() <= text.len(), "{piece}");
    }
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

/// Go: `TestCleanNameHidesCredentials`.
#[test]
fn clean_name_hides_credentials() {
    for (name, want) in [
        ("user.name", "user.name"),
        (
            "url.git@github.com:.insteadof",
            "url.git@github.com:.insteadof",
        ),
        (
            "http.https://me:secret@h.invalid/.proxy",
            "http.https://h.invalid/.proxy",
        ),
        (
            "http.https://*.h.invalid.proxy",
            "http.https://*.h.invalid.proxy",
        ),
        (
            "credential.https://h.invalid.helper",
            "credential.https://h.invalid.helper",
        ),
        (
            "url.ssh://git:secret@h.invalid/.insteadof",
            "url.ssh://git@h.invalid/.insteadof",
        ),
        (
            "http.https://me:se/cret@h.invalid/.proxy",
            "http.an unusual https address.proxy",
        ),
    ] {
        assert_eq!(clean_name(name), want);
    }
}
