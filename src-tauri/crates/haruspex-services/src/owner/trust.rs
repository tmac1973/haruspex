//! Who may use the owner API without a token.
//!
//! Tokens always work. On top of them, Settings → Remote control → Who can
//! connect can let in, with no token at all:
//!
//! - **These computers:** a list of hostnames or IP addresses. Hostnames are
//!   looked up on the LAN when the server starts and again every
//!   [`LOOK_UP_EVERY`] while it runs ([`keep_looking_up`]), so a computer
//!   whose address DHCP changes keeps working, and its old address stops.
//! - **Anyone on my network:** any private address (RFC 1918, IPv6 unique-
//!   local and link-local) and this computer itself.
//!
//! Trusting an address trusts every program on that computer, including its
//! web browser, and so every web page it opens. Two checks keep a page from
//! using that trust (`server.rs` applies them):
//!
//! - the request must carry `X-Haruspex: 1`, which a page on another site
//!   can't add without a CORS preflight this server never answers;
//! - its `Host` must be one of this computer's own names
//!   ([`host_is_ours`]). Without that, a page could point a domain of its own
//!   at this computer ("DNS rebinding") and call the API as a same-origin
//!   page, Origin check and all.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::sync_util::LockExt;

/// How long a hostname's addresses are trusted after they were looked up.
const TRUSTED_FOR: Duration = Duration::from_secs(60);

/// How often a running server looks the listed names up. A lookup or two may
/// fail within [`TRUSTED_FOR`] before the computer is refused.
const LOOK_UP_EVERY: Duration = Duration::from_secs(20);

/// The longest one lookup may take: a name server that doesn't answer holds
/// neither a request nor the server's start up for longer.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum AccessMode {
    /// Only devices with a token.
    #[default]
    Tokens,
    /// Tokens, and the listed computers without one.
    Trusted,
    /// Tokens, and anyone on a private network without one.
    Lan,
}

/// Settings' answer to "who can connect without a token".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct OwnerAccess {
    pub mode: AccessMode,
    /// Hostnames or IP addresses, for [`AccessMode::Trusted`].
    pub trusted_hosts: Vec<String>,
    /// An extra name this computer is reached by (Settings' link address,
    /// e.g. `box.lan`), allowed as a `Host` alongside its own names.
    #[serde(default)]
    pub extra_host: Option<String>,
    /// Remote control only: a computer let in without a token may also read
    /// and change settings (`Scope::Settings`). Off unless ticked; guest chat
    /// has no settings to change.
    #[serde(default)]
    pub trusted_settings: bool,
}

/// A listed computer and the addresses it was last found at, for Settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TrustedHost {
    pub name: String,
    /// Empty when the name couldn't be found.
    pub addresses: Vec<String>,
}

pub struct Trust {
    access: Mutex<OwnerAccess>,
    /// Hostname -> (when looked up, what it resolved to).
    resolved: Mutex<HashMap<String, (Instant, Vec<IpAddr>)>>,
}

impl Default for Trust {
    fn default() -> Self {
        Trust {
            access: Mutex::new(OwnerAccess::default()),
            resolved: Mutex::new(HashMap::new()),
        }
    }
}

/// Private, unique-local, link-local, or this computer.
pub fn is_local_network(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_link_local() || v4.is_loopback(),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_local_network(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            v6.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}

/// This computer's name, as the LAN knows it.
pub fn system_hostname() -> Option<String> {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: the buffer is valid for its whole length, and gethostname
        // writes at most that many bytes.
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
        if rc == 0 {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            let name = String::from_utf8_lossy(&buf[..end]).trim().to_string();
            if !name.is_empty() {
                return Some(name);
            }
        }
        None
    }
    #[cfg(not(unix))]
    {
        std::env::var("COMPUTERNAME").ok().filter(|h| !h.is_empty())
    }
}

/// The host in a link address from Settings (Remote control's or Guest
/// chat's), however it was typed: `box.lan`, `box.lan:8788` and
/// `https://box.lan:8788/x` all give `box.lan`. A missing scheme reads as
/// `https://`. The host comes lowercase, with no port, no trailing dot, no
/// IPv6 brackets, and a non-ASCII name in its `xn--` form, which is what a
/// certificate and a `Host` header hold. `None` when there is no host.
pub fn link_host(raw: &str) -> Option<String> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    let with_scheme = if text.contains("://") {
        text.to_string()
    } else {
        format!("https://{text}")
    };
    let host = match url::Url::parse(&with_scheme).ok()?.host()? {
        url::Host::Domain(name) => name.trim_end_matches('.').to_string(),
        url::Host::Ipv4(ip) => ip.to_string(),
        url::Host::Ipv6(ip) => ip.to_string(),
    };
    (!host.is_empty()).then_some(host)
}

/// The host part of a `Host` header: no port, no IPv6 brackets.
fn host_name(host: &str) -> &str {
    let host = host.trim();
    if let Some(rest) = host.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(rest);
    }
    match host.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name,
        _ => host,
    }
}

/// Whether a request's `Host` names this computer: an IP address (rebinding
/// needs a domain name), `localhost`, this computer's hostname (bare or
/// `.local`), or the extra name from Settings.
pub fn host_is_ours(host: &str, own_name: Option<&str>, extra: Option<&str>) -> bool {
    let name = host_name(host).trim_end_matches('.').to_ascii_lowercase();
    if name.is_empty() {
        return false;
    }
    if name.parse::<IpAddr>().is_ok() || name == "localhost" {
        return true;
    }
    if let Some(own) = own_name.map(str::to_ascii_lowercase) {
        let short = own.split('.').next().unwrap_or(&own).to_string();
        if name == own || name == short || name == format!("{short}.local") {
            return true;
        }
    }
    extra
        .map(|e| {
            let e = e.trim();
            let e = e.split_once("://").map(|(_, rest)| rest).unwrap_or(e);
            host_name(e.split('/').next().unwrap_or(e))
                .trim_end_matches('.')
                .eq_ignore_ascii_case(&name)
        })
        .unwrap_or(false)
}

impl Trust {
    pub fn set(&self, access: OwnerAccess) {
        let mut current = self.access.lock_or_recover();
        if current.trusted_hosts != access.trusted_hosts {
            // A computer still listed is still known.
            self.resolved
                .lock_or_recover()
                .retain(|name, _| access.trusted_hosts.iter().any(|h| h.trim() == name));
        }
        let changed = *current != access;
        *current = access;
        drop(current);
        if changed {
            haruspex_core::access::changed();
        }
    }

    pub fn access(&self) -> OwnerAccess {
        self.access.lock_or_recover().clone()
    }

    /// The addresses `name` stands for: itself if it is one, else a lookup,
    /// cached for [`TRUSTED_FOR`].
    async fn addresses(&self, name: &str) -> Vec<IpAddr> {
        let name = name.trim();
        if let Ok(ip) = name.parse::<IpAddr>() {
            return vec![ip];
        }
        if let Some((at, ips)) = self.resolved.lock_or_recover().get(name) {
            if at.elapsed() < TRUSTED_FOR {
                return ips.clone();
            }
        }
        let ips = look_up(name).await;
        self.found(name, ips)
    }

    /// Keep what a lookup of `name` found, and give what it stands for now.
    /// One that failed leaves the last answer for as long as it is trusted.
    fn found(&self, name: &str, ips: Option<Vec<IpAddr>>) -> Vec<IpAddr> {
        let mut resolved = self.resolved.lock_or_recover();
        let last = resolved
            .get(name)
            .filter(|(at, _)| at.elapsed() < TRUSTED_FOR)
            .map(|(_, ips)| ips.clone());
        if let (None, Some(last)) = (&ips, &last) {
            return last.clone();
        }
        let ips = ips.unwrap_or_default();
        resolved.insert(name.to_string(), (Instant::now(), ips.clone()));
        // An address it no longer has may have a page open.
        if last.is_some_and(|last| last != ips) {
            haruspex_core::access::changed();
        }
        ips
    }

    /// Put `access` into effect ([`Self::set`]) once its names have been
    /// looked up, so a computer it lists isn't refused meanwhile. Names found
    /// within [`LOOK_UP_EVERY`] aren't looked up again: taking a computer off
    /// the list doesn't wait for the others.
    pub async fn look_up_and_set(&self, access: OwnerAccess) {
        if access.mode == AccessMode::Trusted {
            let unknown: Vec<&str> = {
                let resolved = self.resolved.lock_or_recover();
                let known = |name: &str| {
                    let found = resolved.get(name);
                    found.is_some_and(|(at, _)| at.elapsed() < LOOK_UP_EVERY)
                };
                let names = access.trusted_hosts.iter().map(|h| h.trim());
                names
                    .filter(|h| h.parse::<IpAddr>().is_err() && !known(h))
                    .collect()
            };
            self.look_up_all(unknown.into_iter()).await;
        }
        self.set(access);
    }

    async fn look_up_all(&self, names: impl Iterator<Item = &str>) {
        futures_util::future::join_all(names.map(|name| async move {
            let ips = look_up(name).await;
            self.found(name, ips);
        }))
        .await;
    }

    /// Look up every listed name again, all at once, if names are what lets
    /// computers in.
    pub async fn look_up_names(&self) {
        let access = self.access();
        if access.mode != AccessMode::Trusted {
            return;
        }
        let names = access
            .trusted_hosts
            .iter()
            .map(|h| h.trim())
            .filter(|h| h.parse::<IpAddr>().is_err());
        self.look_up_all(names).await;
    }

    /// Whether `peer` may connect without a token, from what is known now:
    /// nothing is looked up, so no request waits. A name last found more than
    /// [`TRUSTED_FOR`] ago stands for no address.
    pub fn trusts_cached(&self, peer: IpAddr) -> bool {
        let access = self.access();
        let peer = match peer {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(peer),
            v4 => v4,
        };
        match access.mode {
            AccessMode::Tokens => false,
            AccessMode::Lan => is_local_network(peer),
            AccessMode::Trusted => {
                let resolved = self.resolved.lock_or_recover();
                for host in &access.trusted_hosts {
                    let h = host.trim();
                    if let Ok(ip) = h.parse::<IpAddr>() {
                        if ip == peer {
                            return true;
                        }
                    } else if let Some((at, ips)) = resolved.get(h) {
                        if at.elapsed() < TRUSTED_FOR && ips.contains(&peer) {
                            return true;
                        }
                    }
                }
                false
            }
        }
    }

    /// Whether `peer` may connect without a token.
    pub async fn trusts(&self, peer: IpAddr) -> bool {
        let access = self.access();
        let peer = match peer {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(peer),
            v4 => v4,
        };
        match access.mode {
            AccessMode::Tokens => false,
            AccessMode::Lan => is_local_network(peer),
            AccessMode::Trusted => {
                for host in &access.trusted_hosts {
                    if self.addresses(host).await.contains(&peer) {
                        return true;
                    }
                }
                false
            }
        }
    }

    /// Each listed computer and where it was found, for Settings.
    pub async fn resolve_all(&self) -> Vec<TrustedHost> {
        let hosts = self.access().trusted_hosts;
        let mut out = Vec::new();
        for name in hosts {
            let addresses = self
                .addresses(&name)
                .await
                .into_iter()
                .map(|ip| ip.to_string())
                .collect();
            out.push(TrustedHost { name, addresses });
        }
        out
    }
}

/// A name's addresses, or `None` when it can't be found, or not within
/// [`LOOKUP_TIMEOUT`].
async fn look_up(name: &str) -> Option<Vec<IpAddr>> {
    let found = tokio::time::timeout(LOOKUP_TIMEOUT, tokio::net::lookup_host((name, 0)))
        .await
        .ok()?
        .ok()?;
    let mut ips: Vec<IpAddr> = found.map(|a| a.ip()).collect();
    ips.sort();
    ips.dedup();
    Some(ips)
}

/// Look the listed names of each of `trusts` up again and again, until
/// `stopping` turns true (or its server is gone).
pub async fn keep_looking_up(
    trusts: Vec<Arc<Trust>>,
    mut stopping: tokio::sync::watch::Receiver<bool>,
) {
    let look_up = async {
        loop {
            tokio::time::sleep(LOOK_UP_EVERY).await;
            for trust in &trusts {
                trust.look_up_names().await;
            }
        }
    };
    tokio::select! {
        _ = stopping.wait_for(|stop| *stop) => {}
        () = look_up => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(name: &str) -> Trust {
        let t = Trust::default();
        t.set(OwnerAccess {
            mode: AccessMode::Trusted,
            trusted_hosts: vec![name.into()],
            ..Default::default()
        });
        t
    }

    /// `name` as if it was found at `addr` this long ago.
    fn found_ago(t: &Trust, name: &str, addr: &str, ago: Duration) {
        let at = Instant::now().checked_sub(ago).unwrap();
        t.resolved
            .lock_or_recover()
            .insert(name.into(), (at, vec![ip(addr)]));
    }

    #[tokio::test]
    async fn a_listed_name_is_trusted_once_looked_up_and_not_by_an_old_address() {
        let t = listing("localhost");
        assert!(!t.trusts_cached(ip("127.0.0.1")), "not looked up yet");
        // Where it was before its address changed.
        found_ago(&t, "localhost", "192.168.1.77", Duration::from_secs(5));
        assert!(t.trusts_cached(ip("192.168.1.77")));
        t.look_up_names().await;
        assert!(t.trusts_cached(ip("127.0.0.1")));
        assert!(!t.trusts_cached(ip("192.168.1.77")), "the old address");
    }

    #[tokio::test]
    async fn an_address_is_not_trusted_for_ever_when_lookups_fail() {
        let name = "no-such-host.invalid";
        let t = listing(name);
        found_ago(&t, name, "192.168.1.77", Duration::from_secs(5));
        t.look_up_names().await;
        assert!(t.trusts_cached(ip("192.168.1.77")), "one failure is let by");
        found_ago(&t, name, "192.168.1.77", TRUSTED_FOR);
        assert!(!t.trusts_cached(ip("192.168.1.77")));
        t.look_up_names().await;
        assert!(!t.trusts_cached(ip("192.168.1.77")));
    }

    #[tokio::test]
    async fn names_are_not_looked_up_while_they_let_nobody_in() {
        let t = Trust::default();
        t.set(OwnerAccess {
            mode: AccessMode::Tokens,
            trusted_hosts: vec!["localhost".into()],
            ..Default::default()
        });
        t.look_up_names().await;
        assert!(t.resolved.lock_or_recover().is_empty());
    }

    #[tokio::test]
    async fn names_are_looked_up_until_the_server_stops() {
        let t = Arc::new(listing("localhost"));
        tokio::time::pause();
        let (stop, stopping) = tokio::sync::watch::channel(false);
        let task = tokio::spawn(keep_looking_up(vec![t.clone()], stopping));
        tokio::time::sleep(LOOK_UP_EVERY + Duration::from_millis(1)).await;
        // The lookup itself runs on a thread, in real time.
        tokio::time::resume();
        for _ in 0..200 {
            if t.trusts_cached(ip("127.0.0.1")) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(t.trusts_cached(ip("127.0.0.1")));
        stop.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("still looking names up")
            .unwrap();
    }

    #[tokio::test]
    async fn a_computer_that_stays_listed_stays_trusted() {
        let list = |names: &[&str]| OwnerAccess {
            mode: AccessMode::Trusted,
            trusted_hosts: names.iter().map(|n| n.to_string()).collect(),
            ..Default::default()
        };
        let t = Trust::default();
        t.look_up_and_set(list(&["localhost", "phone.invalid"]))
            .await;
        assert!(t.trusts_cached(ip("127.0.0.1")), "looked up already");
        let ago = Duration::from_secs(5);
        found_ago(&t, "phone.invalid", "192.168.1.77", ago);
        t.set(list(&["localhost"]));
        assert!(t.trusts_cached(ip("127.0.0.1")));
        assert!(!t.trusts_cached(ip("192.168.1.77")));
        // Listed again, it is found anew.
        t.set(list(&["localhost", "phone.invalid"]));
        assert!(!t.trusts_cached(ip("192.168.1.77")));
    }

    #[test]
    fn a_link_address_gives_its_host_however_it_was_typed() {
        let host = |raw: &str| link_host(raw);
        for raw in [
            "box.lan",
            "box.lan:8788",
            "box.lan.",
            "BOX.lan",
            " https://box.lan:8788/x ",
            "https://box.lan:443",
            "http://box.lan.:80/",
        ] {
            assert_eq!(host(raw).as_deref(), Some("box.lan"), "{raw:?}");
        }
        assert_eq!(host("192.168.1.9:8788").as_deref(), Some("192.168.1.9"));
        assert_eq!(host("https://[fe80::1]:8788/").as_deref(), Some("fe80::1"));
        assert_eq!(host("bücher.lan").as_deref(), Some("xn--bcher-kva.lan"));
        for raw in ["", "  ", "not a host", "https://", "."] {
            assert_eq!(host(raw), None, "{raw:?}");
        }
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn the_local_network_is_private_and_link_local_addresses() {
        for local in [
            "192.168.1.20",
            "10.0.0.5",
            "172.16.4.4",
            "169.254.1.1",
            "127.0.0.1",
            "fd12::1",
            "fe80::1",
            "::1",
            "::ffff:192.168.1.20",
        ] {
            assert!(is_local_network(ip(local)), "{local}");
        }
        for public in ["8.8.8.8", "172.32.0.1", "100.64.0.1", "2001:db8::1"] {
            assert!(!is_local_network(ip(public)), "{public}");
        }
    }

    #[test]
    fn only_this_computers_names_are_ours() {
        let own = Some("asmodean");
        for ours in [
            "192.168.1.174:8788",
            "[fe80::1]:8788",
            "localhost:8788",
            "asmodean:8788",
            "ASMODEAN.local:8788",
            "box.lan:8788",
        ] {
            assert!(
                host_is_ours(ours, own, Some("http://box.lan:8788")),
                "{ours}"
            );
        }
        for theirs in ["evil.example:8788", "asmodean.evil.example:8788", ""] {
            assert!(
                !host_is_ours(theirs, own, Some("http://box.lan")),
                "{theirs}"
            );
        }
    }

    #[tokio::test]
    async fn tokens_mode_trusts_nobody() {
        let t = Trust::default();
        assert!(!t.trusts(ip("127.0.0.1")).await);
    }

    #[tokio::test]
    async fn lan_mode_trusts_private_addresses_only() {
        let t = Trust::default();
        t.set(OwnerAccess {
            mode: AccessMode::Lan,
            ..Default::default()
        });
        assert!(t.trusts(ip("192.168.1.20")).await);
        assert!(!t.trusts(ip("8.8.8.8")).await);
    }

    #[tokio::test]
    async fn trusted_mode_trusts_the_listed_computers() {
        let t = Trust::default();
        t.set(OwnerAccess {
            mode: AccessMode::Trusted,
            trusted_hosts: vec!["192.168.1.20".into(), "localhost".into()],
            extra_host: None,
            trusted_settings: false,
        });
        assert!(t.trusts(ip("192.168.1.20")).await);
        assert!(t.trusts(ip("127.0.0.1")).await, "localhost resolves");
        assert!(!t.trusts(ip("192.168.1.21")).await);
        let found = t.resolve_all().await;
        assert_eq!(found[0].addresses, vec!["192.168.1.20".to_string()]);
        assert!(found[1].addresses.iter().any(|a| a == "127.0.0.1"));
    }

    #[tokio::test]
    async fn a_name_that_cannot_be_found_trusts_nothing() {
        let t = Trust::default();
        t.set(OwnerAccess {
            mode: AccessMode::Trusted,
            trusted_hosts: vec!["no-such-host.invalid".into()],
            extra_host: None,
            trusted_settings: false,
        });
        assert!(!t.trusts(ip("127.0.0.1")).await);
        assert!(t.resolve_all().await[0].addresses.is_empty());
    }
}
