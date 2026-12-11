//! Which proxy a request goes through, copied from Go's `http.ProxyFromEnvironment`
//! (`golang.org/x/net/http/httpproxy`, Go 1.27.2).
//!
//! `ureq` reads the proxy variables differently (`ALL_PROXY` first, one proxy for every
//! scheme, its own `NO_PROXY` rules), so the client picks the proxy here and hands it
//! to `ureq`. Host names that aren't ASCII are matched as written; Go converts them to
//! Punycode first (see `docs/rust/PORTING.md`).

use std::fmt;
use std::net::IpAddr;

use ureq::http::Uri;

/// The proxy settings read from the environment (Go: `httpproxy.Config`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProxyEnv {
    /// `HTTP_PROXY` or `http_proxy`.
    pub(crate) http: String,
    /// `HTTPS_PROXY` or `https_proxy`.
    pub(crate) https: String,
    /// `NO_PROXY` or `no_proxy`.
    pub(crate) no_proxy: String,
    /// `REQUEST_METHOD` is set: a CGI program, where `HTTP_PROXY` can come from a header.
    pub(crate) cgi: bool,
}

/// Why no connection can be made (the request then fails as a network error).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ProxyError {
    /// `HTTP_PROXY` is set in a CGI program.
    Cgi,
    /// The request URL can't be read.
    BadUrl,
}

impl fmt::Display for ProxyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Cgi => {
                "refusing to use HTTP_PROXY value in CGI environment; see golang.org/s/cgihttpproxy"
            }
            Self::BadUrl => "invalid request URL",
        })
    }
}

/// Go's `getEnvAny`: the first of `names` that is set and not empty.
fn env_any(names: &[&str]) -> String {
    names
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default()
}

impl ProxyEnv {
    /// Go's `httpproxy.FromEnvironment`.
    pub(crate) fn from_env() -> Self {
        Self {
            http: env_any(&["HTTP_PROXY", "http_proxy"]),
            https: env_any(&["HTTPS_PROXY", "https_proxy"]),
            no_proxy: env_any(&["NO_PROXY", "no_proxy"]),
            cgi: std::env::var_os("REQUEST_METHOD").is_some_and(|v| !v.is_empty()),
        }
    }

    /// Go's `proxyForURL`: the proxy URL for `url`, or `None` to connect directly.
    pub(crate) fn proxy_for(&self, url: &str) -> Result<Option<String>, ProxyError> {
        let uri: Uri = url.parse().map_err(|_| ProxyError::BadUrl)?;
        let scheme = uri.scheme_str().unwrap_or_default();
        let proxy = match scheme {
            "https" => &self.https,
            "http" => {
                if !self.http.is_empty() && self.cgi {
                    return Err(ProxyError::Cgi);
                }
                &self.http
            }
            _ => return Ok(None),
        };
        if proxy.is_empty() {
            return Ok(None);
        }
        let host = uri.host().unwrap_or_default();
        let host = host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(host);
        let port = uri
            .port_u16()
            .unwrap_or(if scheme == "https" { 443 } else { 80 });
        if !self.use_proxy(host, &port.to_string()) {
            return Ok(None);
        }
        Ok(Some(parse_proxy(proxy)))
    }

    /// Go's `useProxy` for the request's host and port.
    fn use_proxy(&self, host: &str, port: &str) -> bool {
        if host == "localhost" {
            return false;
        }
        let ip = host.parse::<IpAddr>().ok().map(|ip| ip.to_canonical());
        if ip.is_some_and(|ip| ip.is_loopback()) {
            return false;
        }
        let host = host.trim().to_lowercase();
        !no_proxy_rules(&self.no_proxy)
            .iter()
            .any(|rule| rule.matches(&host, port, ip))
    }
}

/// Go's `parseProxy` for the forms that occur: a value without a scheme is read as
/// `http://` plus the value.
fn parse_proxy(proxy: &str) -> String {
    if proxy.contains("://") {
        proxy.to_owned()
    } else {
        format!("http://{proxy}")
    }
}

/// One `NO_PROXY` entry (Go: the matchers of `httpproxy.config.init`).
#[derive(Debug)]
enum Rule {
    /// `*`: nothing uses the proxy.
    All,
    /// An address with a prefix length.
    Cidr(IpAddr, u8),
    /// One address, and the port when one was given.
    Ip(IpAddr, String),
    /// A domain (stored with a leading `.`), the port when one was given, and whether
    /// the domain itself matches too (it was written without a leading `.` or `*.`).
    Domain(String, String, bool),
}

impl Rule {
    fn matches(&self, host: &str, port: &str, ip: Option<IpAddr>) -> bool {
        match self {
            Self::All => true,
            Self::Cidr(net, bits) => ip.is_some_and(|ip| in_cidr(ip, *net, *bits)),
            Self::Ip(rule, rule_port) => {
                ip == Some(*rule) && (rule_port.is_empty() || rule_port == port)
            }
            Self::Domain(domain, rule_port, match_host) => {
                (host.ends_with(domain.as_str()) || (*match_host && host == &domain[1..]))
                    && (rule_port.is_empty() || rule_port == port)
            }
        }
    }
}

/// Go's `IPNet.Contains`, with both addresses in canonical form (an IPv4 address and
/// its IPv6-mapped form are the same).
fn in_cidr(ip: IpAddr, net: IpAddr, bits: u8) -> bool {
    match (ip, net) {
        (IpAddr::V4(ip), IpAddr::V4(net)) => {
            let mask = u32::MAX.checked_shl(32 - u32::from(bits)).unwrap_or(0);
            u32::from(ip) & mask == u32::from(net) & mask
        }
        (IpAddr::V6(ip), IpAddr::V6(net)) => {
            let mask = u128::MAX.checked_shl(128 - u32::from(bits)).unwrap_or(0);
            u128::from(ip) & mask == u128::from(net) & mask
        }
        _ => false,
    }
}

/// Go's `net.ParseCIDR` for `addr/bits`, in canonical form.
fn parse_cidr(p: &str) -> Option<(IpAddr, u8)> {
    let (addr, bits) = p.split_once('/')?;
    if bits.is_empty() || bits.len() > 3 || !bits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if bits.len() > 1 && bits.starts_with('0') {
        return None;
    }
    let ip: IpAddr = addr.parse().ok()?;
    let bits: u8 = bits.parse().ok()?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    if bits > max {
        return None;
    }
    // A mapped IPv4 network with 96 bits or more is an IPv4 network.
    Some(match ip {
        IpAddr::V6(v6) if v6.to_ipv4_mapped().is_some() && bits >= 96 => {
            (IpAddr::V4(v6.to_ipv4_mapped()?), bits - 96)
        }
        _ => (ip, bits),
    })
}

/// Go's `config.init`: the `NO_PROXY` rules in order.
fn no_proxy_rules(no_proxy: &str) -> Vec<Rule> {
    let mut rules = Vec::new();
    for p in no_proxy.split(',') {
        let p = p.trim().to_lowercase();
        if p.is_empty() {
            continue;
        }
        if p == "*" {
            return vec![Rule::All];
        }
        if let Some((net, bits)) = parse_cidr(&p) {
            rules.push(Rule::Cidr(net, bits));
            continue;
        }
        let (host, port) = match split_host_port(&p) {
            Some((host, port)) => {
                if host.is_empty() {
                    continue;
                }
                (host.to_owned(), port.to_owned())
            }
            None => (p.clone(), String::new()),
        };
        let host = host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .map_or(host.clone(), str::to_owned);
        if let Ok(ip) = host.parse::<IpAddr>() {
            rules.push(Rule::Ip(ip.to_canonical(), port));
            continue;
        }
        if host.is_empty() {
            continue;
        }
        let host = host
            .strip_prefix("*.")
            .map_or(host.clone(), |h| format!(".{h}"));
        let (domain, match_host) = if host.starts_with('.') {
            (host, false)
        } else {
            (format!(".{host}"), true)
        };
        rules.push(Rule::Domain(domain, port, match_host));
    }
    rules
}

/// Go's `net.SplitHostPort`: the host (without brackets) and port, or `None` where Go
/// returns an error.
pub(crate) fn split_host_port(hostport: &str) -> Option<(&str, &str)> {
    let colon = hostport.rfind(':')?;
    let (host, rest_from) = if hostport.starts_with('[') {
        let end = hostport.find(']')?;
        if end + 1 != colon {
            return None;
        }
        (&hostport[1..end], end + 1)
    } else {
        let host = &hostport[..colon];
        if host.contains(':') {
            return None;
        }
        (host, 0)
    };
    if hostport[rest_from..colon].contains('[')
        || host.contains('[')
        || host.contains(']')
        || hostport[colon + 1..].contains(']')
    {
        return None;
    }
    Some((host, &hostport[colon + 1..]))
}

#[cfg(test)]
#[path = "proxy_tests.rs"]
mod tests;
