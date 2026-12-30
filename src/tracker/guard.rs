//! Keeps trackers out of the home network. A name is judged by the address it really leads to.

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// Resolves names for a tracker. Only the addresses the user entered may lead home.
pub(super) struct Guard {
    pub entered: Vec<String>,
}

#[derive(Debug)]
pub(super) struct Forbidden;
impl std::fmt::Display for Forbidden {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("The tracker points to a forbidden address")
    }
}
impl std::error::Error for Forbidden {}

impl Resolve for Guard {
    fn resolve(&self, name: Name) -> Resolving {
        let entered = self.entered.iter().any(|h| h == name.as_str());
        Box::pin(async move {
            let all: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            let list: Vec<SocketAddr> = all.iter().filter(|a| entered || !inside(a.ip())).copied().collect();
            if list.is_empty() && !all.is_empty() {
                return Err(Forbidden.into());
            }
            Ok(Box::new(list.into_iter()) as Addrs)
        })
    }
}

/// Whether an address is not on the public internet.
pub(super) fn inside(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_private() || v.is_loopback() || v.is_link_local() || v.is_multicast() || o[0] == 0 || o[0] >= 240 || (o[0] == 100 && o[1] & 0xc0 == 64)
        }
        IpAddr::V6(v) => {
            let s = v.segments();
            // An IPv4 address can be wrapped inside: mapped, translated (NAT64) or tunnelled (6to4).
            let wrapped = match s {
                [0, 0, 0, 0, 0, 0xffff | 0, a, b] | [0x64, 0xff9b, 0, 0, 0, 0, a, b] | [0x2002, a, b, ..] => Some(Ipv4Addr::from(((a as u32) << 16) | b as u32)),
                _ => None,
            };
            v.is_loopback() || v.is_multicast() || s[0] & 0xfe00 == 0xfc00 || s[0] & 0xffc0 == 0xfe80 || wrapped.is_some_and(|w| inside(w.into()))
        }
    }
}
