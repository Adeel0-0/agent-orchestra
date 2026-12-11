//! Cases checked against Go 1.27.2 with `golang.org/x/net/http/httpproxy` (which
//! `net/http`'s `ProxyFromEnvironment` uses): every expected value is what Go returned.

use super::*;

fn env(http: &str, https: &str, no_proxy: &str) -> ProxyEnv {
    ProxyEnv {
        http: http.to_owned(),
        https: https.to_owned(),
        no_proxy: no_proxy.to_owned(),
        cgi: false,
    }
}

fn pick(e: &ProxyEnv, url: &str) -> Result<Option<String>, ProxyError> {
    e.proxy_for(url)
}

#[test]
fn the_scheme_picks_the_variable() {
    let e = env("http://h:1", "http://s:2", "");
    assert_eq!(
        pick(&e, "https://openrouter.ai/api/v1"),
        Ok(Some("http://s:2".to_owned()))
    );
    assert_eq!(
        pick(&e, "http://example.com/api"),
        Ok(Some("http://h:1".to_owned()))
    );
    let only_http = env("http://h:1", "", "");
    assert_eq!(pick(&only_http, "https://openrouter.ai/api/v1"), Ok(None));
}

#[test]
fn a_proxy_without_a_scheme_gets_http() {
    let e = env("", "proxy.local:3128", "");
    assert_eq!(
        pick(&e, "https://openrouter.ai"),
        Ok(Some("http://proxy.local:3128".to_owned()))
    );
}

#[test]
fn localhost_and_loopback_never_use_the_proxy() {
    let e = env("http://h:1", "http://s:2", "");
    for url in [
        "http://localhost:8080/x",
        "http://127.0.0.1:9/x",
        "http://127.200.0.1/x",
        "http://[::1]:80/x",
        "http://[::ffff:127.0.0.1]/x",
    ] {
        assert_eq!(pick(&e, url), Ok(None), "{url}");
    }
    // Go compares "localhost" before lowercasing.
    assert_eq!(
        pick(&e, "http://LOCALHOST/x"),
        Ok(Some("http://h:1".to_owned()))
    );
}

#[test]
fn no_proxy_matches_like_go() {
    let e = env(
        "",
        "http://s:2",
        " Example.COM , .sub.org,*.star.net, 10.0.0.0/8, 192.168.1.5, host.io:8443, [2001:db8::1]:443 ,,",
    );
    for (url, direct) in [
        ("https://example.com", true),
        ("https://a.example.com", true),
        ("https://notexample.com", false),
        ("https://sub.org", false),
        ("https://x.sub.org", true),
        ("https://star.net", false),
        ("https://a.star.net", true),
        ("https://10.1.2.3", true),
        ("https://11.1.2.3", false),
        ("https://192.168.1.5", true),
        ("https://192.168.1.6", false),
        ("https://host.io:8443", true),
        ("https://host.io", false),
        ("https://[2001:db8::1]", true),
        ("https://[2001:db8::1]:8443", false),
    ] {
        let want = if direct {
            None
        } else {
            Some("http://s:2".to_owned())
        };
        assert_eq!(pick(&e, url), Ok(want), "{url}");
    }
}

#[test]
fn a_star_turns_the_proxy_off() {
    let e = env("", "http://s:2", "foo, *");
    assert_eq!(pick(&e, "https://openrouter.ai"), Ok(None));
}

#[test]
fn cgi_refuses_http_proxy_only() {
    let mut e = env("http://h:1", "http://s:2", "");
    e.cgi = true;
    assert_eq!(pick(&e, "http://example.com"), Err(ProxyError::Cgi));
    assert_eq!(
        pick(&e, "https://example.com"),
        Ok(Some("http://s:2".to_owned()))
    );
}

#[test]
fn split_host_port_matches_go() {
    for (input, want) in [
        ("host:80", Some(("host", "80"))),
        ("[::1]:80", Some(("::1", "80"))),
        ("host", None),
        ("::1", None),
        ("[::1]", None),
        ("[::1]x:80", None),
        (":80", Some(("", "80"))),
        ("a]:80", None),
    ] {
        assert_eq!(split_host_port(input), want, "{input}");
    }
}
