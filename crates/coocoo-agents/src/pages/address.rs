//! Addresses of pages: taken apart, checked for logins, and from where they open.

use std::net::{IpAddr, Ipv4Addr, TcpListener, UdpSocket};

use coocoo_proto::{ApiError, ApiResult, PageReach};

const MAX_LEN: usize = 500;
/// A value in the address that long is no word somebody typed.
const RANDOM_LEN: usize = 20;
/// Names of parameters that let somebody in.
const SECRET_NAMES: [&str; 10] = ["token", "secret", "passw", "pwd", "auth", "session", "signature", "credential", "apikey", "api_key"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Address {
    pub https: bool,
    /// Without the brackets of IPv6, in lower case.
    pub host: String,
    pub port: u16,
    /// Path, query and fragment; starts with `/`.
    pub rest: String,
}

impl Address {
    pub fn parse(url: &str) -> ApiResult<Self> {
        let bad = || ApiError::invalid(format!("`{url}` is not a full http(s) address, like http://localhost:5173/"));
        let url = url.trim();
        if url.len() > MAX_LEN || url.contains(|c: char| c.is_whitespace() || c.is_control() || c == '\\') {
            return Err(bad());
        }
        let (https, tail) = match url.split_once("://") {
            Some((scheme, tail)) if scheme.eq_ignore_ascii_case("http") => (false, tail),
            Some((scheme, tail)) if scheme.eq_ignore_ascii_case("https") => (true, tail),
            _ => return Err(bad()),
        };
        let (authority, rest) = tail.split_at(tail.find(['/', '?', '#']).unwrap_or(tail.len()));
        if authority.contains('@') {
            return Err(ApiError::invalid("not stored: the address holds a login. Give it without"));
        }
        let (host, port) = match authority.strip_prefix('[') {
            Some(v6) => {
                let (host, port) = v6.split_once(']').ok_or_else(bad)?;
                host.parse::<std::net::Ipv6Addr>().map_err(|_| bad())?;
                (host, port.strip_prefix(':').or(port.is_empty().then_some("")).ok_or_else(bad)?)
            }
            None => authority.split_once(':').unwrap_or((authority, "")),
        };
        if host.is_empty() || !host.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':')) {
            return Err(bad());
        }
        let port = if port.is_empty() { if https { 443 } else { 80 } } else { port.parse().ok().filter(|p| *p != 0).ok_or_else(bad)? };
        let rest = if rest.starts_with('/') { rest.to_owned() } else { format!("/{rest}") };
        Ok(Self { https, host: host.to_lowercase(), port, rest })
    }

    pub fn url(&self) -> String {
        let scheme = if self.https { "https" } else { "http" };
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        let port = if self.port == if self.https { 443 } else { 80 } { String::new() } else { format!(":{}", self.port) };
        format!("{scheme}://{host}{port}{}", self.rest)
    }

    pub fn at(&self, host: impl ToString) -> Self {
        Self { host: host.to_string(), ..self.clone() }
    }

    pub fn same_server(&self, other: &Self) -> bool {
        (self.https, &self.host, self.port) == (other.https, &other.host, other.port)
    }

    fn ip(&self) -> Option<IpAddr> {
        self.host.parse::<IpAddr>().ok().map(|ip| ip.to_canonical())
    }

    /// Whether the address itself lets somebody in: a parameter named so, or a long random value.
    pub fn lets_in(&self) -> bool {
        let Some(at) = self.rest.find(['?', '#']) else { return false };
        self.rest[at..].split(['?', '#', '&', ';', '/']).filter(|part| !part.is_empty()).any(|part| {
            let (name, value) = part.split_once('=').map_or(("", part), |(n, v)| (n, v));
            let name = name.to_lowercase();
            let random = value.len() >= RANDOM_LEN && value.contains(|c: char| c.is_ascii_digit()) && value.contains(|c: char| c.is_ascii_alphabetic());
            random || (!value.is_empty() && (name == "key" || name == "code" || name == "sig" || SECRET_NAMES.iter().any(|s| name.contains(s))))
        })
    }

    /// Of this computer alone: `localhost`, or listening everywhere here.
    pub fn is_loopback(&self) -> bool {
        self.host == "localhost" || self.host.ends_with(".localhost") || self.ip().is_some_and(|ip| ip.is_loopback() || ip.is_unspecified())
    }

    /// Whether it is an address of this computer.
    pub fn is_here(&self) -> bool {
        // Only its own addresses can be bound.
        self.is_loopback() || self.ip().is_some_and(|ip| TcpListener::bind((ip, 0)).is_ok()) || is_own_name(&self.host)
    }

    pub fn reach(&self) -> PageReach {
        if self.is_loopback() {
            return PageReach::Host;
        }
        let private = match self.ip() {
            Some(IpAddr::V4(ip)) => ip.is_private() || ip.is_link_local() || is_shared(ip),
            Some(IpAddr::V6(ip)) => ip.is_unique_local() || ip.is_unicast_link_local(),
            None => !self.host.contains('.') || [".local", ".lan", ".home", ".internal", ".home.arpa", ".fritz.box", ".ts.net"].iter().any(|end| self.host.ends_with(end)),
        };
        if private { PageReach::Home } else { PageReach::Anywhere }
    }
}

/// `100.64.0.0/10`, as Tailscale gives them out.
fn is_shared(ip: Ipv4Addr) -> bool {
    ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64
}

fn is_own_name(host: &str) -> bool {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: the buffer is as long as stated; its last byte stays 0.
        if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len() - 1) } != 0 {
            return false;
        }
        let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
        let own = String::from_utf8_lossy(&buf[..end]).to_lowercase();
        let short = own.split('.').next().unwrap_or_default();
        !short.is_empty() && (host == own || host == short || host == format!("{short}.local"))
    }
    #[cfg(not(unix))]
    {
        let _ = host;
        false
    }
}

/// This computer's address in its network (a UDP "connect" sends nothing).
pub(super) fn network_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(url: &str) -> Address {
        Address::parse(url).unwrap()
    }

    #[test]
    fn addresses_are_taken_apart_and_put_together() {
        for (given, url) in [
            ("http://LOCALHOST:5173", "http://localhost:5173/"),
            ("https://example.org:443/a?b=c#d", "https://example.org/a?b=c#d"),
            ("http://[::1]:80?x=1", "http://[::1]/?x=1"),
            (" http://10.0.0.5:8095/guide/ ", "http://10.0.0.5:8095/guide/"),
        ] {
            assert_eq!(parsed(given).url(), url);
        }
        for bad in ["localhost:5173", "ftp://a", "http://", "http://:80", "http://a:0", "http://a:70000", "http://[::1", "http://a b", "http://a\\@b", "http://u:p@a/", "javascript:alert(1)"] {
            assert!(Address::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_address_that_lets_in_is_known() {
        for url in ["http://a/#token=x", "http://a/?access_token=x", "http://a/?key=1", "http://a/#/board?apikey=1", "http://a/?s=4f6a8b0c2d4e6f8091a2", "http://a/#4f6a8b0c2d4e6f8091a2", "http://a/?PASSWORD=x"] {
            assert!(parsed(url).lets_in(), "{url}");
        }
        for url in ["http://a/", "http://a/?page=2&sort=name", "http://a/#/settings", "http://a/?token=", "http://a/#some-long-heading-of-a-page"] {
            assert!(!parsed(url).lets_in(), "{url}");
        }
    }

    #[test]
    fn reach_follows_the_address() {
        for (url, reach) in [
            ("http://127.0.0.1:1", PageReach::Host),
            ("http://localhost", PageReach::Host),
            ("http://app.localhost", PageReach::Host),
            ("http://[::1]:1", PageReach::Host),
            ("http://10.1.2.3", PageReach::Home),
            ("http://100.100.1.1", PageReach::Home),
            ("http://box:80", PageReach::Home),
            ("http://box.local", PageReach::Home),
            ("https://example.org", PageReach::Anywhere),
            ("http://203.0.113.9", PageReach::Anywhere),
        ] {
            assert_eq!(parsed(url).reach(), reach, "{url}");
        }
        assert!(parsed("http://127.0.0.1:1").is_here() && parsed("http://0.0.0.0:1").is_here());
        assert!(!parsed("http://203.0.113.9").is_here() && !parsed("https://example.org").is_here());
    }
}
