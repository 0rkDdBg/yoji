//! Rules for what yoji fetches: http(s) on the internet, nothing on the local
//! machine or network. Also parses the proxy as the user entered it.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use url::{Host, Url};

/// Name suffixes that are only meaningful on the local network.
const LOCAL: &[&str] = &[".local", ".lan", ".internal", ".home.arpa", ".localhost", ".localdomain", ".ts.net"];

fn blocked_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || o[0] == 0
        // Shared address space (RFC 6598): carrier-grade NAT and VPN overlays.
        || (o[0] == 100 && (o[1] & 0xc0) == 64)
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        || o[0] >= 240
}

pub(crate) fn blocked(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => blocked_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return blocked_v4(v4);
            }
            let s = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] == 0x2001 && s[1] == 0x0db8)
        }
    }
}

/// Returns whether yoji may fetch this URL. `loopback` allows the tests' own
/// server.
pub(crate) fn allowed(url: &Url, loopback: bool) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    match url.host() {
        Some(Host::Ipv4(ip)) => (loopback && ip.is_loopback()) || !blocked(IpAddr::V4(ip)),
        Some(Host::Ipv6(ip)) => (loopback && ip.is_loopback()) || !blocked(IpAddr::V6(ip)),
        Some(Host::Domain(d)) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            d.contains('.') && !LOCAL.iter().any(|s| d.ends_with(s))
        }
        None => false,
    }
}

/// DNS resolver used without a proxy. A name that resolves to the local
/// network is refused like the address itself.
pub(crate) struct Public {
    pub loopback: bool,
}

impl Resolve for Public {
    fn resolve(&self, name: Name) -> Resolving {
        let loopback = self.loopback;
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            let ok: Vec<SocketAddr> =
                found.into_iter().filter(|a| (loopback && a.ip().is_loopback()) || !blocked(a.ip())).collect();
            if ok.is_empty() {
                return Err(format!("{host} 指向本机或局域网").into());
            }
            Ok(Box::new(ok.into_iter()) as Addrs)
        })
    }
}

/// Converts the proxy the user entered into the form yoji uses. The scheme is
/// `http://` (the default) or `socks5://`. SOCKS becomes `socks5h`, so the
/// proxy resolves names and nothing is looked up locally either.
pub fn proxy_url(written: &str) -> Result<String, String> {
    let s = written.trim();
    let full = if s.contains("://") { s.to_owned() } else { format!("http://{s}") };
    let url = Url::parse(&full).map_err(|_| format!("看不懂这个代理地址：{s}"))?;
    let scheme = match url.scheme() {
        "http" => "http",
        "https" => "https",
        "socks5" | "socks5h" => "socks5h",
        other => return Err(format!("不支持 {other} 代理，用 http:// 或 socks5://")),
    };
    let host = match url.host() {
        Some(Host::Ipv6(ip)) => format!("[{ip}]"),
        Some(h) if !h.to_string().is_empty() => h.to_string(),
        _ => return Err("要写上代理的地址和端口，比如 127.0.0.1:7890".into()),
    };
    let Some(port) = url.port_or_known_default() else {
        return Err("要写上代理的端口，比如 socks5://127.0.0.1:7890".into());
    };
    if !matches!(url.path(), "" | "/") || url.query().is_some() {
        return Err("代理地址只要协议、地址和端口".into());
    }
    let auth = match (url.username(), url.password()) {
        ("", None) => String::new(),
        (user, None) => format!("{user}@"),
        (user, Some(pass)) => format!("{user}:{pass}@"),
    };
    Ok(format!("{scheme}://{auth}{host}:{port}"))
}

/// Returns the host and port the proxy listens on, for checking that
/// something is listening there.
pub fn proxy_endpoint(proxy: &str) -> Option<(String, u16)> {
    let url = Url::parse(proxy).ok()?;
    let host = url.host_str()?.trim_matches(['[', ']']).to_owned();
    Some((host, url.port_or_known_default()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_local_addresses() {
        for bad in [
            "http://127.0.0.1/a.png",
            "http://0x7f.1/a.png",
            "http://2130706433/a.png",
            "http://[::1]/a.png",
            "http://[::ffff:192.168.1.1]/a.png",
            "http://192.168.0.1/a.png",
            "http://10.0.0.8/a.png",
            "http://100.64.0.5/a.png",
            "http://169.254.169.254/latest/meta-data",
            "http://localhost/a.png",
            "http://nas.local/a.png",
            "http://laptop.tail1234.ts.net/a.png",
            "http://router/a.png",
            "file:///etc/passwd",
            "ftp://example.com/a.png",
        ] {
            assert!(!allowed(&Url::parse(bad).unwrap(), false), "{bad}");
        }
        for ok in ["https://cdn.example.com/a.png", "http://93.184.216.34/a.png", "https://[2606:4700::1]/a.png"] {
            assert!(allowed(&Url::parse(ok).unwrap(), false), "{ok}");
        }
    }

    #[test]
    fn parses_proxy_url() {
        assert_eq!(proxy_url("127.0.0.1:7890").unwrap(), "http://127.0.0.1:7890");
        assert_eq!(proxy_url(" socks5://127.0.0.1:7890 ").unwrap(), "socks5h://127.0.0.1:7890");
        assert_eq!(proxy_url("http://u:p@[::1]:8080/").unwrap(), "http://u:p@[::1]:8080");
        assert!(proxy_url("socks5://127.0.0.1").is_err());
        assert!(proxy_url("ftp://x:1").is_err());
        assert!(proxy_url("http://x:1/path").is_err());
        assert_eq!(proxy_endpoint("socks5h://127.0.0.1:7890"), Some(("127.0.0.1".into(), 7890)));
        assert_eq!(proxy_endpoint("http://[::1]:8080"), Some(("::1".into(), 8080)));
    }
}
