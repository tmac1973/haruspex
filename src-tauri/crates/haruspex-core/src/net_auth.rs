//! Shared leaf networking and token-comparison helpers breaking the
//! `owner ↔ peers ↔ remote` module cycle.

use std::net::{IpAddr, SocketAddr, UdpSocket};

/// Constant-time token comparison. Empty tokens never match.
pub fn token_matches(expected: &str, provided: &str) -> bool {
    let expected = expected.as_bytes();
    let provided = provided.as_bytes();
    if expected.len() != provided.len() || expected.is_empty() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in expected.iter().zip(provided.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

/// Best-effort primary LAN IP address via a non-sending UDP route probe.
pub fn lan_address() -> Option<IpAddr> {
    for probe in ["8.8.8.8:80", "1.1.1.1:80"] {
        let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else {
            continue;
        };
        let Ok(target) = probe.parse::<SocketAddr>() else {
            continue;
        };
        if socket.connect(target).is_err() {
            continue;
        }
        if let Ok(addr) = socket.local_addr() {
            let ip = addr.ip();
            if !ip.is_loopback() && !ip.is_unspecified() {
                return Some(ip);
            }
        }
    }
    None
}
