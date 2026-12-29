//! Where a request came from: a network without a password, the home network, outside, or it cannot be told and is refused.

use axum::http::HeaderMap;
use ipnet::IpNet;
use std::net::IpAddr;

#[derive(Debug, Clone)]
pub struct Access {
    /// Networks without a password from the environment variable, none by default. The user adds more in Settings.
    pub free: Vec<IpNet>,
    /// Proxies whose X-Forwarded-For header is trusted. None by default.
    pub proxies: Vec<IpNet>,
    /// Allowed host names besides IP addresses and localhost.
    pub hosts: Vec<String>,
}

fn nets(list: &str) -> anyhow::Result<Vec<IpNet>> {
    list.split(',').map(str::trim).filter(|s| !s.is_empty()).map(|s| {
        s.parse::<IpNet>().or_else(|_| s.parse::<IpAddr>().map(IpNet::from)).map_err(|_| anyhow::anyhow!("invalid network: {s}"))
    }).collect()
}

/// Private ranges including VPN. A password sign-in works from here even without HTTPS and outside access.
pub const HOME: &str = "127.0.0.0/8,::1,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16,169.254.0.0/16,100.64.0.0/10,fc00::/7,fe80::/10";

fn home() -> &'static [IpNet] {
    static HOMES: std::sync::LazyLock<Vec<IpNet>> = std::sync::LazyLock::new(|| nets(HOME).unwrap_or_default());
    &HOMES
}

/// A network the user may free from the password: a private one, or their own IPv6 range from the provider.
pub fn homely(text: &str) -> anyhow::Result<IpNet> {
    let net = nets(text)?.into_iter().next().ok_or_else(|| anyhow::anyhow!("invalid network: {text}"))?.trunc();
    let own = matches!(net, IpNet::V6(n) if n.prefix_len() >= 48 && n.addr().segments()[0] & 0xe000 == 0x2000);
    anyhow::ensure!(own || home().iter().any(|h| h.contains(&net)), "{net} is not a home network. Only a private range, such as 192.168.1.0/24, can go without a password");
    Ok(net)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Origin {
    /// From a network without a password.
    Free(IpAddr),
    /// From the home network, a sign-in is needed.
    Home(IpAddr),
    Outside(IpAddr),
    Refused,
}

impl Access {
    pub fn new(free: &str, proxies: &str, hosts: &str) -> anyhow::Result<Self> {
        Ok(Self {
            free: nets(free)?,
            proxies: nets(proxies)?,
            hosts: hosts.split(',').map(|h| h.trim().to_lowercase()).filter(|h| !h.is_empty()).collect(),
        })
    }

    pub fn origin(&self, peer: IpAddr, headers: &HeaderMap, own: &[IpNet]) -> Origin {
        // Only the internet comes through Cloudflare. NPM could pass its visitor off as a local one.
        let cloudflare = ["cf-connecting-ip", "cf-ray"].iter().any(|h| headers.contains_key(*h));
        let Some(ip) = self.client(peer, headers).filter(|_| self.host_ok(headers)) else { return Origin::Refused };
        if !cloudflare && (within(&self.free, ip) || within(own, ip)) {
            return Origin::Free(ip);
        }
        if !cloudflare && within(home(), ip) {
            return Origin::Home(ip);
        }
        // From outside only through our own proxy and HTTPS, neither the password nor the cookie may travel unencrypted.
        if self.secure(peer, headers) { Origin::Outside(ip) } else { Origin::Refused }
    }

    /// Whether the browser talks to our proxy over HTTPS.
    pub fn secure(&self, peer: IpAddr, headers: &HeaderMap) -> bool {
        let head = |n: &str| headers.get(n).and_then(|v| v.to_str().ok()).unwrap_or_default();
        let https = head("x-forwarded-proto").split(',').next_back().is_some_and(|p| p.trim() == "https") || (headers.contains_key("cf-ray") && head("cf-visitor").contains("\"https\""));
        within(&self.proxies, peer.to_canonical()) && https
    }

    /// The real client address. When the proxy headers were sent by somebody untrusted
    /// (for example cloudflared in the same Docker network), the address is unknown.
    fn client(&self, peer: IpAddr, headers: &HeaderMap) -> Option<IpAddr> {
        let peer = peer.to_canonical();
        let forwarded = ["x-forwarded-for", "forwarded", "x-real-ip", "cf-connecting-ip", "cf-ray"];
        if !within(&self.proxies, peer) {
            return (!forwarded.iter().any(|h| headers.contains_key(*h))).then_some(peer);
        }
        // From right to left: the first address that is not our proxy.
        let mut chain = vec![];
        for v in headers.get_all("x-forwarded-for") {
            for part in v.to_str().ok()?.split(',') {
                chain.push(part.trim().parse::<IpAddr>().ok()?.to_canonical());
            }
        }
        chain.into_iter().rev().find(|ip| !within(&self.proxies, *ip))
    }

    /// Prevents a foreign page from reading a service without a password through forged DNS.
    fn host_ok(&self, headers: &HeaderMap) -> bool {
        let name = host(headers);
        name == "localhost" || name.parse::<IpAddr>().is_ok() || self.hosts.contains(&name)
    }
}

/// The host name without the port.
pub fn host(headers: &HeaderMap) -> String {
    let host = headers.get("host").and_then(|h| h.to_str().ok()).unwrap_or_default();
    match host.strip_prefix('[') {
            Some(v6) => v6.split(']').next().unwrap_or(""),
            None => host.split(':').next().unwrap_or(""),
        }
        .to_lowercase()
}

fn within(nets: &[IpNet], ip: IpAddr) -> bool {
    nets.iter().any(|n| n.contains(&ip))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(peer: &str, proxies: &str, headers: &[(&'static str, &str)]) -> bool {
        let a = Access::new(HOME, proxies, "ransackarr.lan").unwrap();
        let mut h = HeaderMap::new();
        h.insert("host", "10.0.0.5:7979".parse().unwrap());
        for (k, v) in headers {
            h.insert(*k, v.parse().unwrap());
        }
        matches!(a.origin(peer.parse().unwrap(), &h, &[]), Origin::Free(_))
    }

    #[test]
    fn local_network() {
        assert!(check("10.0.0.20", "", &[]));
        assert!(check("::ffff:192.168.1.4", "", &[]));
        assert!(!check("8.8.8.8", "", &[]));
    }

    #[test]
    fn a_tunnel_in_the_docker_network_is_refused() {
        assert!(!check("172.19.0.9", "", &[("cf-connecting-ip", "8.8.8.8")]));
        assert!(!check("172.19.0.9", "", &[("x-forwarded-for", "10.0.0.20")]));
    }

    #[test]
    fn trusted_proxy() {
        assert!(check("172.19.0.9", "172.19.0.9", &[("x-forwarded-for", "10.0.0.20")]));
        assert!(!check("172.19.0.9", "172.19.0.9", &[("x-forwarded-for", "10.0.0.20, 8.8.8.8")]));
        assert!(!check("172.19.0.9", "172.19.0.9", &[]));
        assert!(!check("172.19.0.9", "172.19.0.9", &[("x-forwarded-for", "10.0.0.20"), ("cf-ray", "1")]));
    }

    #[test]
    fn outside_only_through_proxy_and_https() {
        let a = Access::new(HOME, "172.19.0.9", "ransackarr.lan").unwrap();
        let from = |peer: &str, headers: &[(&'static str, &str)]| {
            let mut h = HeaderMap::new();
            h.insert("host", "ransackarr.lan".parse().unwrap());
            for (k, v) in headers { h.insert(*k, v.parse().unwrap()); }
            a.origin(peer.parse().unwrap(), &h, &[])
        };
        let out = Origin::Outside("8.8.8.8".parse().unwrap());
        assert_eq!(from("172.19.0.9", &[("x-forwarded-for", "8.8.8.8"), ("x-forwarded-proto", "https")]), out);
        // A forged local address at the beginning does not help.
        assert_eq!(from("172.19.0.9", &[("x-forwarded-for", "10.0.0.20, 8.8.8.8"), ("x-forwarded-proto", "https")]), out);
        assert_eq!(from("172.19.0.9", &[("x-forwarded-for", "8.8.8.8"), ("x-forwarded-proto", "http")]), Origin::Refused);
        assert_eq!(from("8.8.8.8", &[]), Origin::Refused);
        assert_eq!(from("8.8.8.8", &[("x-forwarded-for", "10.0.0.20"), ("x-forwarded-proto", "https")]), Origin::Refused);
        // Cloudflare is never the local network.
        assert!(matches!(from("172.19.0.9", &[("x-forwarded-for", "10.0.0.20"), ("cf-ray", "1"), ("x-forwarded-proto", "https")]), Origin::Outside(_)));
    }

    #[test]
    fn sign_in_is_needed_by_default() {
        let a = Access::new("", "", "").unwrap();
        let mut h = HeaderMap::new();
        h.insert("host", "192.168.1.5:7979".parse().unwrap());
        let ip: IpAddr = "192.168.1.20".parse().unwrap();
        assert_eq!(a.origin(ip, &h, &[]), Origin::Home(ip));
        assert_eq!(a.origin(ip, &h, &[homely("192.168.1.77/24").unwrap()]), Origin::Free(ip));
        assert_eq!(a.origin("127.0.0.1".parse().unwrap(), &h, &[]), Origin::Home("127.0.0.1".parse().unwrap()));
        assert_eq!(a.origin("8.8.8.8".parse().unwrap(), &h, &[]), Origin::Refused);
    }

    #[test]
    fn network_without_a_password() {
        assert_eq!(homely(" 192.168.1.77/24 ").unwrap().to_string(), "192.168.1.0/24");
        for ok in ["10.0.0.5", "100.64.0.0/10", "2a02:1234:5678::/64"] { assert!(homely(ok).is_ok(), "{ok}"); }
        for bad in ["", "0.0.0.0/0", "8.8.8.8", "192.0.0.0/8", "::/0", "2000::/3", "::ffff:0:0/96", "::ffff:8.8.8.8", "text"] { assert!(homely(bad).is_err(), "{bad}"); }
    }

    #[test]
    fn foreign_host() {
        assert!(!check("10.0.0.20", "", &[("host", "zly.example")]));
        assert!(check("10.0.0.20", "", &[("host", "Ransackarr.lan:7979")]));
        assert!(check("::1", "", &[("host", "[::1]:7979")]));
    }
}
