//! Go: `http.ProxyFromEnvironment`. Every expected answer below was printed by a Go
//! program (go1.27.2) that calls it with exactly these variables and URL; `ERR` is
//! Go's CGI refusal.

use super::super::target;
use super::*;

/// The variables, the URL and Go's answer.
type Case = (
    &'static [(&'static str, &'static str)],
    &'static str,
    &'static str,
);

#[rustfmt::skip]
const CASES: &[Case] = &[
        (&[("HTTPS_PROXY", "proxy.example:3128")], "https://openrouter.ai/api/v1", "http://proxy.example:3128"),
        (&[("HTTPS_PROXY", "proxy.example:3128")], "http://openrouter.ai/api/v1", "DIRECT"),
        (&[("HTTP_PROXY", "http://hp:1")], "https://openrouter.ai/x", "DIRECT"),
        (&[("HTTP_PROXY", "http://hp:1")], "http://openrouter.ai/x", "http://hp:1"),
        (&[("https_proxy", "http://lower:1")], "https://openrouter.ai/x", "http://lower:1"),
        (&[("HTTPS_PROXY", "http://up:1"), ("https_proxy", "http://lower:1")], "https://openrouter.ai/x", "http://up:1"),
        (&[("ALL_PROXY", "http://all:1")], "https://openrouter.ai/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1")], "https://localhost:8080/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1")], "https://LOCALHOST/x", "http://p:1"),
        (&[("HTTPS_PROXY", "http://p:1")], "https://127.0.0.1/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1")], "https://127.5.6.7:99/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1")], "https://[::1]:99/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1")], "https://[::ffff:127.0.0.1]/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "*")], "https://openrouter.ai/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "openrouter.ai")], "https://openrouter.ai/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "openrouter.ai")], "https://api.openrouter.ai/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", ".openrouter.ai")], "https://openrouter.ai/x", "http://p:1"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", ".openrouter.ai")], "https://api.openrouter.ai/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "*.openrouter.ai")], "https://openrouter.ai/x", "http://p:1"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "*.openrouter.ai")], "https://a.openrouter.ai/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "OpenRouter.AI")], "https://OPENROUTER.ai/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "router.ai")], "https://openrouter.ai/x", "http://p:1"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "openrouter.ai:443")], "https://openrouter.ai/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "openrouter.ai:8443")], "https://openrouter.ai/x", "http://p:1"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "openrouter.ai:8443")], "https://openrouter.ai:8443/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "10.0.0.0/8")], "https://10.1.2.3/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "10.0.0.0/8")], "https://11.1.2.3/x", "http://p:1"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "10.1.2.3")], "https://10.1.2.3/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "10.1.2.3:443")], "https://10.1.2.3/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "10.1.2.3:80")], "https://10.1.2.3/x", "http://p:1"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "[2001:db8::1]:443")], "https://[2001:db8::1]/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "2001:db8::1")], "https://[2001:db8::1]/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "2001:db8::/32")], "https://[2001:db8::5]/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "::ffff:10.0.0.0/104")], "https://10.2.3.4/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "10.0.0.0/0")], "https://99.2.3.4/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "10.1.2.3")], "https://[::ffff:10.1.2.3]/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "1.2.3.4")], "https://1.2.3.4.nip.io/x", "http://p:1"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "nip.io")], "https://1.2.3.4.nip.io/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", ":80")], "https://openrouter.ai/x", "http://p:1"),
        (&[("HTTPS_PROXY", "http://p:1"), ("no_proxy", "openrouter.ai")], "https://openrouter.ai/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", ""), ("no_proxy", "openrouter.ai")], "https://openrouter.ai/x", "DIRECT"),
        (&[("HTTP_PROXY", "http://hp:1"), ("REQUEST_METHOD", "GET")], "http://example.com/x", "ERR"),
        (&[("HTTPS_PROXY", "http://p:1"), ("REQUEST_METHOD", "GET")], "https://example.com/x", "http://p:1"),
        (&[("HTTPS_PROXY", "socks5://s:1080")], "https://openrouter.ai/x", "socks5://s:1080"),
        (&[("HTTPS_PROXY", "https://user:pw@sp:443")], "https://openrouter.ai/x", "https://user:pw@sp:443"),
        (&[("HTTPS_PROXY", "")], "https://openrouter.ai/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", " foo.com , openrouter.ai ")], "https://openrouter.ai/x", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "foo.com,openrouter.ai:80,api.openrouter.ai")], "https://openrouter.ai/x", "http://p:1"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "10.0.0.0/08")], "https://10.9.0.1/", "DIRECT"),
        (&[("HTTPS_PROXY", "http://p:1"), ("NO_PROXY", "10.0.0.1/33")], "https://10.0.0.1/", "http://p:1"),
];

#[test]
fn proxy_choice_matches_go() {
    for (vars, url, want) in CASES {
        let env = ProxyEnv::from_lookup(|name| {
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_owned())
        });
        let Some((scheme, host, port)) = target(url) else {
            panic!("{url} did not parse");
        };
        let got = match env.choose(&scheme, &host, &port) {
            ProxyChoice::Direct => "DIRECT".to_owned(),
            ProxyChoice::Via(proxy) => proxy,
            ProxyChoice::RefusedInCgi => "ERR".to_owned(),
        };
        assert_eq!(&got, want, "{vars:?} {url}");
    }
}

#[test]
fn split_host_port_matches_go() {
    assert_eq!(split_host_port("a.b:80"), Some(("a.b", "80")));
    assert_eq!(split_host_port("[::1]:80"), Some(("::1", "80")));
    assert_eq!(split_host_port("a.b:"), Some(("a.b", "")));
    assert_eq!(split_host_port("a.b"), None);
    assert_eq!(split_host_port("::1"), None);
    assert_eq!(split_host_port("[::1]"), None);
    assert_eq!(split_host_port("[a]b:80"), None);
}
