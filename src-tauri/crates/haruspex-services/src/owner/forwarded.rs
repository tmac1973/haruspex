//! The address a request came from when a reverse proxy stands in front.
//!
//! Behind a proxy every connection comes from the proxy, so the sign-in
//! throttle, the trusted-network check and "this computer only" would all see
//! one address. For a connection from a proxy the server was told to trust
//! (`haruspex-server --trusted-proxy`), the client is read from
//! `X-Forwarded-For` instead: the right-most address in it that isn't itself
//! a trusted proxy. Anything left of that was written by the client, who can
//! put whatever it likes there. A connection from anywhere else keeps its own
//! address, whatever headers it sends.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::extract::ConnectInfo;
use axum::http::HeaderMap;
use ipnet::IpNet;

use super::tls_listen::PeerAddr;

const FORWARDED_FOR: &str = "x-forwarded-for";

/// The proxies whose `X-Forwarded-For` is believed. Empty in the desktop app.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrustedProxies(Vec<IpNet>);

impl TrustedProxies {
    pub fn new(nets: Vec<IpNet>) -> Self {
        Self(nets)
    }

    /// An address (`10.0.0.5`, `::1`) or a range (`10.0.0.0/24`).
    pub fn parse_one(s: &str) -> Result<IpNet, String> {
        let s = s.trim();
        s.parse::<IpNet>()
            .or_else(|_| s.parse::<IpAddr>().map(IpNet::from))
            .map_err(|_| format!("{s} is not an address or a range like 10.0.0.0/24"))
    }

    /// Add one, as [`parse_one`](Self::parse_one) reads it.
    pub fn add(&mut self, s: &str) -> Result<(), String> {
        self.0.push(Self::parse_one(s)?);
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn trusts(&self, ip: IpAddr) -> bool {
        let ip = ip.to_canonical();
        self.0.iter().any(|net| net.contains(&ip))
    }

    /// Who sent a request that reached us from `peer`.
    pub fn client(&self, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
        let peer = peer.to_canonical();
        if !self.trusts(peer) {
            return peer;
        }
        let hops: Vec<&str> = headers
            .get_all(FORWARDED_FOR)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .map(str::trim)
            .collect();
        let mut client = peer;
        for hop in hops.iter().rev() {
            // Garbled: nothing further left can be believed either.
            let Some(ip) = parse_hop(hop) else {
                break;
            };
            client = ip;
            if !self.trusts(ip) {
                break;
            }
        }
        client
    }
}

/// One `X-Forwarded-For` entry: an address, maybe with a port
/// (`10.0.0.5:443`, `[::1]:443`).
fn parse_hop(hop: &str) -> Option<IpAddr> {
    if let Ok(ip) = hop.parse::<IpAddr>() {
        return Some(ip.to_canonical());
    }
    hop.parse::<SocketAddr>()
        .ok()
        .map(|a| a.ip().to_canonical())
}

/// Middleware: put the client's address, as [`TrustedProxies::client`] finds
/// it, where every route and core read the peer's. Outermost, so the
/// throttle, the trust check and "this computer only" all see it.
pub async fn rewrite_peer(
    axum::extract::State(proxies): axum::extract::State<Arc<TrustedProxies>>,
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if let Some(ConnectInfo(PeerAddr(addr))) =
        req.extensions().get::<ConnectInfo<PeerAddr>>().copied()
    {
        let client = proxies.client(addr.ip(), req.headers());
        if client != addr.ip() {
            req.extensions_mut()
                .insert(ConnectInfo(PeerAddr(SocketAddr::new(client, 0))));
        }
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proxies(list: &[&str]) -> TrustedProxies {
        TrustedProxies::new(
            list.iter()
                .map(|s| TrustedProxies::parse_one(s).unwrap())
                .collect(),
        )
    }

    fn headers(values: &[&str]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for v in values {
            h.append(FORWARDED_FOR, v.parse().unwrap());
        }
        h
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn addresses_and_ranges_parse() {
        assert!(TrustedProxies::parse_one("127.0.0.1").is_ok());
        assert!(TrustedProxies::parse_one("::1").is_ok());
        assert!(TrustedProxies::parse_one(" 10.0.0.0/24 ").is_ok());
        assert!(TrustedProxies::parse_one("proxy.lan").is_err());
        assert!(TrustedProxies::parse_one("10.0.0.0/40").is_err());
    }

    #[test]
    fn a_trusted_proxy_names_the_client() {
        let p = proxies(&["127.0.0.1"]);
        let h = headers(&["203.0.113.7"]);
        assert_eq!(p.client(ip("127.0.0.1"), &h), ip("203.0.113.7"));
    }

    #[test]
    fn anyone_else_keeps_their_own_address() {
        let p = proxies(&["127.0.0.1"]);
        let h = headers(&["127.0.0.1"]);
        assert_eq!(p.client(ip("192.168.1.9"), &h), ip("192.168.1.9"));
        // And with no proxies at all, nobody's header counts.
        assert_eq!(
            TrustedProxies::default().client(ip("127.0.0.1"), &h),
            ip("127.0.0.1")
        );
    }

    #[test]
    fn what_the_client_wrote_itself_is_not_believed() {
        // The client sent "X-Forwarded-For: 127.0.0.1"; the proxy added
        // the address it really came from.
        let p = proxies(&["10.0.0.0/24"]);
        let h = headers(&["127.0.0.1, 198.51.100.4"]);
        assert_eq!(p.client(ip("10.0.0.2"), &h), ip("198.51.100.4"));
    }

    #[test]
    fn a_chain_of_trusted_proxies_is_walked() {
        let p = proxies(&["10.0.0.0/24", "127.0.0.1"]);
        let h = headers(&["198.51.100.4, 10.0.0.3", "10.0.0.2"]);
        assert_eq!(p.client(ip("127.0.0.1"), &h), ip("198.51.100.4"));
    }

    #[test]
    fn a_garbled_entry_stops_the_walk() {
        let p = proxies(&["127.0.0.1", "10.0.0.0/24"]);
        let h = headers(&["198.51.100.4, unknown, 10.0.0.3"]);
        assert_eq!(p.client(ip("127.0.0.1"), &h), ip("10.0.0.3"));
    }

    #[test]
    fn ports_and_mapped_addresses_are_read() {
        let p = proxies(&["127.0.0.1"]);
        let h = headers(&["[2001:db8::1]:443"]);
        assert_eq!(p.client(ip("::ffff:127.0.0.1"), &h), ip("2001:db8::1"));
        let h = headers(&["198.51.100.4:51000"]);
        assert_eq!(p.client(ip("127.0.0.1"), &h), ip("198.51.100.4"));
    }

    #[test]
    fn a_proxy_with_no_header_is_itself() {
        let p = proxies(&["127.0.0.1"]);
        assert_eq!(
            p.client(ip("127.0.0.1"), &HeaderMap::new()),
            ip("127.0.0.1")
        );
    }
}
