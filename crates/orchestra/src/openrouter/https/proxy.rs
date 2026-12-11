//! Which proxy a request uses, as Go's `http.ProxyFromEnvironment` decides it
//! (`golang.org/x/net/http/httpproxy`): `HTTPS_PROXY` for `https` URLs and
//! `HTTP_PROXY` for `http` ones (the upper-case name first, each only when not empty),
//! never for `localhost` or a loopback address, and not for hosts that `NO_PROXY`
//! lists. `ALL_PROXY` is ignored, as in Go. The variables are read once, when the
//! transport is built (Go reads them once per process).

use std::net::IpAddr;

/// The proxy settings read from the environment (Go: `httpproxy.Config` after
/// `init`). No `Debug`: a proxy value can hold a user name and password.
#[derive(Clone, Default)]
pub(crate) struct ProxyEnv {
    http: Option<String>,
    https: Option<String>,
    cgi: bool,
    all: bool,
    ips: Vec<IpMatch>,
    domains: Vec<DomainMatch>,
}

/// What a request should do (Go: the result of `proxyForURL`). No `Debug`, for the
/// same reason.
#[derive(PartialEq, Eq)]
pub(crate) enum ProxyChoice {
    /// Connect directly.
    Direct,
    /// Go through this proxy URL, which always has a scheme.
    Via(String),
    /// Go refuses `HTTP_PROXY` in a CGI environment (`REQUEST_METHOD` set).
    RefusedInCgi,
}

#[derive(Clone, Debug)]
enum IpMatch {
    Cidr(IpAddr, u8),
    Ip(IpAddr, String),
}

#[derive(Clone, Debug)]
struct DomainMatch {
    host: String,
    port: String,
    match_host: bool,
}

impl ProxyEnv {
    /// Reads the process environment (Go: `httpproxy.FromEnvironment`).
    pub(crate) fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Reads the variables through `lookup`, so tests need not change the process
    /// environment.
    pub(crate) fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let any = |names: [&str; 2]| {
            names
                .into_iter()
                .find_map(|name| lookup(name).filter(|value| !value.is_empty()))
        };
        let mut env = Self {
            http: any(["HTTP_PROXY", "http_proxy"]).map(|p| parse_proxy(&p)),
            https: any(["HTTPS_PROXY", "https_proxy"]).map(|p| parse_proxy(&p)),
            cgi: lookup("REQUEST_METHOD").is_some_and(|v| !v.is_empty()),
            ..Self::default()
        };
        env.parse_no_proxy(&any(["NO_PROXY", "no_proxy"]).unwrap_or_default());
        env
    }

    /// Go: `config.init`'s loop over `NO_PROXY`.
    fn parse_no_proxy(&mut self, list: &str) {
        for entry in list.split(',') {
            let entry = entry.trim().to_lowercase();
            if entry.is_empty() {
                continue;
            }
            if entry == "*" {
                self.all = true;
                return;
            }
            if let Some((ip, bits)) = parse_cidr(&entry) {
                self.ips.push(IpMatch::Cidr(ip, bits));
                continue;
            }
            let (mut host, port) = match split_host_port(&entry) {
                Some((host, port)) => {
                    if host.is_empty() {
                        continue;
                    }
                    (host.to_owned(), port.to_owned())
                }
                None => (entry.clone(), String::new()),
            };
            if host.len() >= 2 && host.starts_with('[') && host.ends_with(']') {
                host = host[1..host.len() - 1].to_owned();
            }
            if let Some(ip) = parse_ip(&host) {
                self.ips.push(IpMatch::Ip(ip, port));
                continue;
            }
            if let Some(rest) = host.strip_prefix("*.") {
                host = format!(".{rest}");
            }
            let match_host = !host.starts_with('.');
            if match_host {
                host = format!(".{host}");
            }
            self.domains.push(DomainMatch {
                host,
                port,
                match_host,
            });
        }
    }

    /// Go: `proxyForURL` for a URL with this scheme, host (without brackets) and
    /// port (empty for the scheme's default).
    pub(crate) fn choose(&self, scheme: &str, host: &str, port: &str) -> ProxyChoice {
        let proxy = match scheme {
            "https" => self.https.as_ref(),
            "http" => self.http.as_ref(),
            _ => None,
        };
        let Some(proxy) = proxy else {
            return ProxyChoice::Direct;
        };
        if scheme == "http" && self.cgi {
            return ProxyChoice::RefusedInCgi;
        }
        let port = if port.is_empty() {
            match scheme {
                "https" => "443",
                _ => "80",
            }
        } else {
            port
        };
        if self.use_proxy(host, port) {
            ProxyChoice::Via(proxy.clone())
        } else {
            ProxyChoice::Direct
        }
    }

    /// Go: `config.useProxy`.
    fn use_proxy(&self, host: &str, port: &str) -> bool {
        if host == "localhost" {
            return false;
        }
        let ip = parse_ip(host);
        if ip.is_some_and(|ip| ip.is_loopback()) {
            return false;
        }
        if self.all {
            return false;
        }
        let host = host.trim().to_lowercase();
        if let Some(ip) = ip
            && self.ips.iter().any(|m| m.matches(ip, port))
        {
            return false;
        }
        ip.is_some() || !self.domains.iter().any(|m| m.matches(&host, port))
    }
}

impl IpMatch {
    fn matches(&self, ip: IpAddr, port: &str) -> bool {
        match self {
            Self::Cidr(net, bits) => cidr_contains(*net, *bits, ip),
            Self::Ip(want, want_port) => *want == ip && (want_port.is_empty() || want_port == port),
        }
    }
}

impl DomainMatch {
    fn matches(&self, host: &str, port: &str) -> bool {
        let hit = host.ends_with(&self.host) || (self.match_host && host == &self.host[1..]);
        hit && (self.port.is_empty() || self.port == port)
    }
}

/// Go: `parseProxy`. A value without a scheme gets `http://`.
fn parse_proxy(value: &str) -> String {
    if value.contains("://") {
        value.to_owned()
    } else {
        format!("http://{value}")
    }
}

/// An IP address, with an IPv4-mapped IPv6 address read as IPv4, as Go compares them.
fn parse_ip(text: &str) -> Option<IpAddr> {
    text.parse::<IpAddr>().ok().map(|ip| ip.to_canonical())
}

/// Go: `net.ParseCIDR`, reduced to what matching needs.
fn parse_cidr(text: &str) -> Option<(IpAddr, u8)> {
    let (addr, bits) = text.split_once('/')?;
    let raw: IpAddr = addr.parse().ok()?;
    if bits.is_empty() || !bits.bytes().all(|b| b.is_ascii_digit()) || bits.len() > 3 {
        return None;
    }
    let bits: u8 = bits.parse().ok()?;
    match raw {
        IpAddr::V4(_) if bits <= 32 => Some((raw, bits)),
        IpAddr::V6(v6) if bits <= 128 => match v6.to_ipv4_mapped() {
            Some(v4) if bits >= 96 => Some((IpAddr::V4(v4), bits - 96)),
            _ => Some((raw, bits)),
        },
        _ => None,
    }
}

fn cidr_contains(net: IpAddr, bits: u8, ip: IpAddr) -> bool {
    match (net, ip) {
        (IpAddr::V4(net), IpAddr::V4(ip)) => {
            let mask = u32::MAX.checked_shl(32 - u32::from(bits)).unwrap_or(0);
            u32::from(net) & mask == u32::from(ip) & mask
        }
        (IpAddr::V6(net), IpAddr::V6(ip)) => {
            let mask = u128::MAX.checked_shl(128 - u32::from(bits)).unwrap_or(0);
            u128::from(net) & mask == u128::from(ip) & mask
        }
        _ => false,
    }
}

/// Go: `net.SplitHostPort`; `None` where Go returns an error.
fn split_host_port(text: &str) -> Option<(&str, &str)> {
    let colon = text.rfind(':')?;
    let (host, open, close) = if text.starts_with('[') {
        let end = text.find(']')?;
        if end + 1 != colon {
            return None;
        }
        (&text[1..end], 1, end + 1)
    } else {
        let host = &text[..colon];
        if host.contains(':') {
            return None;
        }
        (host, 0, 0)
    };
    if text[open..].contains('[') || text[close..].contains(']') {
        return None;
    }
    Some((host, &text[colon + 1..]))
}

#[cfg(test)]
#[path = "proxy_tests.rs"]
mod tests;
