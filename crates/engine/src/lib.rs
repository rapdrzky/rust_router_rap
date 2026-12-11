pub mod auth;
pub mod codes;
pub mod config;
pub mod domain;
pub mod egress;
pub mod errors;
pub mod http;
pub mod tokens;
pub mod upstream;

use std::sync::{Arc, LazyLock};
pub type SharedState = Arc<sqlx::SqlitePool>;

pub fn forwarded_client_ip(
    headers: &axum::http::HeaderMap,
    peer: &std::net::SocketAddr,
) -> Option<String> {
    if !is_trusted_proxy(&peer.ip()) {
        return None;
    }
    // Cloudflare and similar edge proxies set an authoritative single-value
    // header; it is only read from a trusted peer.
    if let Some(value) = headers
        .get("cf-connecting-ip")
        .and_then(|v| v.to_str().ok())
        && let Some(ip) = parse_ip(value)
    {
        return Some(ip);
    }
    if let Some(value) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        // Walk from the right: the leftmost entry is client-supplied, so a
        // client can forge it. The first hop that is not one of our own
        // proxies is the closest address we can trust.
        let hops: Vec<&str> = value
            .split(',')
            .map(str::trim)
            .filter(|hop| !hop.is_empty())
            .collect();
        for hop in hops.iter().rev() {
            let Some(ip) = hop.parse::<std::net::IpAddr>().ok() else {
                continue;
            };
            // Dual-stack peers surface as `::ffff:a.b.c.d`; compare and report
            // the canonical form so IPv4 CIDRs and loopback checks apply.
            let ip = canonical_ip(ip);
            if !is_trusted_proxy(&ip) {
                return Some(ip.to_string());
            }
        }
    }
    headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .and_then(parse_ip)
}

/// Collapse IPv4-mapped IPv6 addresses (`::ffff:127.0.0.1`) to their IPv4 form.
/// Dual-stack listeners report IPv4 peers in mapped form, which would otherwise
/// miss every IPv4 loopback shortcut and IPv4 trusted-proxy CIDR.
fn canonical_ip(ip: std::net::IpAddr) -> std::net::IpAddr {
    match ip {
        std::net::IpAddr::V6(v6) => v6.to_canonical(),
        v4 => v4,
    }
}

fn parse_ip(value: &str) -> Option<String> {
    value
        .trim()
        .parse::<std::net::IpAddr>()
        .ok()
        .map(|ip| canonical_ip(ip).to_string())
}

pub fn resolve_client_ip(headers: &axum::http::HeaderMap, peer: &std::net::SocketAddr) -> String {
    forwarded_client_ip(headers, peer).unwrap_or_else(|| peer.ip().to_string())
}

pub struct PeerIp(pub Option<std::net::IpAddr>);
impl<S: Send + Sync> axum::extract::FromRequestParts<S> for PeerIp {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        let peer = parts
            .extensions
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|ci| ci.0);
        Ok(PeerIp(peer.map(|p| p.ip())))
    }
}

pub fn is_trusted_proxy(ip: &std::net::IpAddr) -> bool {
    let ip = canonical_ip(*ip);
    if ip.is_loopback() || ip.is_unspecified() {
        return true;
    }
    if !TRUSTED_PROXIES.is_empty() {
        return TRUSTED_PROXIES
            .iter()
            .any(|(net, prefix)| cidr_contains(*net, *prefix, ip));
    }
    false
}

static TRUSTED_PROXIES: LazyLock<Vec<(std::net::IpAddr, u8)>> = LazyLock::new(|| {
    std::env::var("RAPROUTER_TRUSTED_PROXIES")
        .ok()
        .map(|s| {
            s.split(',')
                .filter_map(|entry| {
                    let entry = entry.trim();
                    if entry.is_empty() {
                        return None;
                    }
                    let (addr, prefix) = entry.split_once('/')?;
                    let addr: std::net::IpAddr = addr.parse().ok()?;
                    let prefix: u8 = prefix.parse().ok()?;
                    Some((addr, prefix))
                })
                .collect()
        })
        .unwrap_or_default()
});

fn cidr_contains(net: std::net::IpAddr, prefix: u8, ip: std::net::IpAddr) -> bool {
    // A mapped IPv6 network (`::ffff:10.0.0.0/104`) is really an IPv4 network
    // whose prefix counts the 96-bit mapping; shift it back before matching.
    let (net, prefix) = match net {
        std::net::IpAddr::V6(v6) => match v6.to_canonical() {
            std::net::IpAddr::V4(v4) => (
                std::net::IpAddr::V4(v4),
                prefix.checked_sub(96).unwrap_or(prefix),
            ),
            std::net::IpAddr::V6(v6) => (std::net::IpAddr::V6(v6), prefix),
        },
        v4 => (v4, prefix),
    };
    match (net, canonical_ip(ip)) {
        (std::net::IpAddr::V4(net), std::net::IpAddr::V4(ip)) => {
            if prefix > 32 {
                return false;
            }
            let mask = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - prefix)
            };
            (u32::from(net) & mask) == (u32::from(ip) & mask)
        }
        (std::net::IpAddr::V6(net), std::net::IpAddr::V6(ip)) => {
            if prefix > 128 {
                return false;
            }
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - prefix)
            };
            (u128::from(net) & mask) == (u128::from(ip) & mask)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_cidr_contains() {
        let net: std::net::IpAddr = "192.168.1.0".parse().unwrap();
        assert!(cidr_contains(net, 24, "192.168.1.1".parse().unwrap()));
        assert!(!cidr_contains(net, 24, "192.168.2.1".parse().unwrap()));
    }
    #[test]
    fn ipv4_mapped_ipv6_peer_is_trusted_loopback() {
        let mapped: std::net::IpAddr = "::ffff:127.0.0.1".parse().unwrap();
        assert_eq!(canonical_ip(mapped).to_string(), "127.0.0.1");
        assert!(is_trusted_proxy(&mapped));
        assert!(is_trusted_proxy(&"::ffff:0.0.0.0".parse().unwrap()));
    }
    #[test]
    fn ipv4_cidr_matches_mapped_peer() {
        let net: std::net::IpAddr = "10.0.0.0".parse().unwrap();
        assert!(cidr_contains(net, 8, "::ffff:10.1.2.3".parse().unwrap()));
        let mapped_net: std::net::IpAddr = "::ffff:10.0.0.0".parse().unwrap();
        assert!(cidr_contains(
            mapped_net,
            104,
            "::ffff:10.1.2.3".parse().unwrap()
        ));
    }
    #[test]
    fn forwarded_client_ip_reads_mapped_trusted_peer_and_hops() {
        use axum::http::HeaderMap;
        use std::net::SocketAddr;
        let mapped_peer: SocketAddr = "[::ffff:127.0.0.1]:5000".parse().unwrap();
        assert!(is_trusted_proxy(&mapped_peer.ip()));
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            "::ffff:8.8.8.8, ::ffff:127.0.0.1".parse().unwrap(),
        );
        assert_eq!(
            forwarded_client_ip(&headers, &mapped_peer),
            Some("8.8.8.8".to_string())
        );
        headers.insert("cf-connecting-ip", "::ffff:9.9.9.9".parse().unwrap());
        assert_eq!(
            forwarded_client_ip(&headers, &mapped_peer),
            Some("9.9.9.9".to_string())
        );
    }
}
pub mod money;
