//! Whether an App Toolchest answers at an address, before any sign-in.
//!
//! `GET /api/info` needs no token. It names the product, its version and the
//! MCP address the server was set up with. Tokens are valid for that address
//! only, so an answer that names another host is one to stop at.
//!
//! A server on the user's network signs its certificate with an authority of
//! its own. It is asked for that one without a check, once, and then again
//! trusting nothing else. Whether to trust it is the user's to say, by its
//! fingerprint.

use std::time::Duration;

use reqwest::{Certificate, Client, Url};
use rustls::CertificateError;

use crate::db::InstanceDb;
use crate::mcp::own_ca::OwnCa;
use crate::net_util::is_loopback_host;
use crate::proxy::{apply_proxy, ProxyConfig};

/// Long enough for a server on the same network, short enough to wait for.
const TIMEOUT: Duration = Duration::from_secs(3);

/// The answer is a few short fields and a certificate.
const MAX_INFO_BYTES: u64 = 64 * 1024;

const INFO: &str = "/api/info";

/// Where App Toolchest listens unless it was set up otherwise, for an address
/// typed without a port: HTTPS, and the port that leads there.
const DEFAULT_PORTS: [(&str, u16); 2] = [("https", 8443), ("http", 8080)];

/// An App Toolchest that answered.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct AppToolchestProbe {
    pub version: String,
    /// Where its MCP endpoint is, by its own account.
    pub mcp_url: String,
    /// The address it is set up for, when that is on another host than the
    /// one asked: a sign-in would not work through this one.
    pub other_address: Option<String>,
    /// The id it keeps when its address changes; none from an older one.
    pub toolchest_id: Option<String>,
    /// Set when its certificate is signed by an authority of its own, which
    /// a person has to accept.
    pub certificate: Option<AppToolchestCertificate>,
}

/// The authority a server offers, checked to have signed its certificate.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct AppToolchestCertificate {
    pub ca_pem: String,
    /// SHA-256 of `ca_pem`, worked out here.
    pub fingerprint: String,
    /// The fingerprint of the one accepted for the saved connection at this
    /// address, when that is another.
    pub replaces: Option<String>,
}

#[derive(serde::Deserialize)]
struct Info {
    name: String,
    #[serde(default)]
    version: String,
    mcp_url: String,
    #[serde(default)]
    server_id: Option<String>,
}

/// What an address that isn't trusted yet says of its authority. Nothing else
/// is read from that answer.
#[derive(serde::Deserialize)]
struct Offer {
    #[serde(default)]
    ca_pem: Option<String>,
}

/// Why an address is no App Toolchest. The one that says most is shown.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum No {
    Nothing,
    Other(String),
    Certificate(String),
}

/// Ask the server at `address` whether it is an App Toolchest. `address` is
/// what the user typed: a scheme and a port are optional.
pub async fn probe(
    address: &str,
    proxy: Option<&ProxyConfig>,
) -> Result<AppToolchestProbe, String> {
    probe_with(address, proxy, &[]).await
}

/// [`probe`], with what is saved to compare: whether the connection at
/// `address` had another certificate.
pub async fn probe_for(db: &InstanceDb, address: &str) -> Result<AppToolchestProbe, String> {
    let proxy = crate::mcp::autostart::saved(db).proxy;
    let mut found = probe(address, proxy.as_ref()).await?;
    if let (Some(offered), Some(saved)) = (&mut found.certificate, super::saved_connection(db)) {
        let here = saved
            .remote_url()
            .is_some_and(|url| crate::mcp::own_ca::same_origin(url, &found.mcp_url));
        let before = saved.own_ca().and_then(|pem| OwnCa::parse(pem).ok());
        offered.replaces = before
            .filter(|ca| here && ca.pem() != offered.ca_pem)
            .map(|ca| ca.fingerprint());
    }
    Ok(found)
}

/// `public`: more authorities everybody trusts, for the tests.
async fn probe_with(
    address: &str,
    proxy: Option<&ProxyConfig>,
    public: &[Certificate],
) -> Result<AppToolchestProbe, String> {
    let places = places(address)?;
    let ask = Ask { proxy, public };
    let answers = futures_util::future::join_all(places.iter().map(|at| ask.follow(at))).await;
    let mut found = Vec::new();
    let mut refused = No::Nothing;
    for answer in answers {
        match answer {
            Ok(probe) => found.push(probe),
            // The first of the ones that say as much.
            Err(no) if rank(&no) > rank(&refused) => refused = no,
            Err(_) => {}
        }
    }
    // One that only leads elsewhere comes last.
    found.sort_by_key(|probe| probe.version.is_empty());
    if let Some(probe) = found.into_iter().next() {
        return Ok(probe);
    }
    Err(match refused {
        No::Nothing => format!("Nothing answers at {}.", shown(address, &places)),
        No::Other(said) | No::Certificate(said) => said,
    })
}

fn rank(no: &No) -> u8 {
    match no {
        No::Nothing => 0,
        No::Other(_) => 1,
        No::Certificate(_) => 2,
    }
}

/// What a request trusts.
#[derive(Clone, Copy)]
enum Trust<'a> {
    /// The authorities this computer trusts.
    System,
    /// This one alone.
    Only(&'a OwnCa),
    /// Anything, to be told of an authority. No credential goes with it.
    Unchecked,
}

enum Reply {
    Body(Vec<u8>),
    /// It sends the question to another address.
    Redirect(Url),
    /// What answers is in front of a server that doesn't.
    Away,
    Other,
}

struct Ask<'a> {
    proxy: Option<&'a ProxyConfig>,
    public: &'a [Certificate],
}

impl Ask<'_> {
    /// [`Self::ask`], following one redirect within the host.
    async fn follow(&self, base: &Url) -> Result<AppToolchestProbe, No> {
        let to = match self.ask(base).await? {
            Ok(found) => return Ok(found),
            Err(to) => to,
        };
        if !same_host(&to, base) {
            // It isn't asked: the user decides whether to go there.
            let elsewhere = origin(&to);
            return Ok(AppToolchestProbe {
                version: String::new(),
                mcp_url: format!("{elsewhere}/mcp"),
                other_address: Some(elsewhere),
                toolchest_id: None,
                certificate: None,
            });
        }
        self.ask(&to).await?.map_err(|_| not_it(base))
    }

    /// What is at `base`, or where it sends the question.
    async fn ask(&self, base: &Url) -> Result<Result<AppToolchestProbe, Url>, No> {
        let (reply, ca) = match self.get(base, Trust::System).await {
            Ok(reply) => (reply, None),
            Err(e) if unknown_authority(&e) => {
                let ca = self.offered(base).await?;
                let reply = self.get(base, Trust::Only(&ca)).await;
                (reply.map_err(|e| self.refused(base, &e))?, Some(ca))
            }
            Err(e) => return Err(self.refused(base, &e)),
        };
        let body = match reply {
            Reply::Body(body) => body,
            Reply::Redirect(to) => return Ok(Err(to)),
            Reply::Away => return Err(away(base)),
            Reply::Other => return Err(not_it(base)),
        };
        read(base, &body, ca).map(Ok)
    }

    /// The authority the server at `base` names, whose own certificate isn't
    /// trusted yet.
    async fn offered(&self, base: &Url) -> Result<OwnCa, No> {
        let untrusted = || {
            No::Certificate(format!(
                "This computer doesn't trust the certificate of {}, and the server names no \
                 authority of its own.",
                origin(base)
            ))
        };
        let reply = self.get(base, Trust::Unchecked).await;
        let body = match reply {
            Ok(Reply::Body(body)) => body,
            Ok(Reply::Away) => return Err(away(base)),
            _ => return Err(untrusted()),
        };
        let offer: Offer = serde_json::from_slice(&body).map_err(|_| untrusted())?;
        OwnCa::parse(&offer.ca_pem.ok_or_else(untrusted)?).map_err(|_| untrusted())
    }

    async fn get(&self, base: &Url, trust: Trust<'_>) -> Result<Reply, reqwest::Error> {
        let mut url = base.clone();
        url.set_path(INFO);
        // Plain HTTP has nothing to check, and a computer with no certificates
        // can't make a client that would.
        let trust = match base.scheme() {
            "http" => Trust::Unchecked,
            _ => trust,
        };
        let response = self.client(trust)?.get(url).send().await?;
        if matches!(response.status().as_u16(), 502..=504) {
            return Ok(Reply::Away);
        }
        if response.status().is_redirection() {
            let to = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|to| base.join(to.to_str().ok()?).ok())
                // Only one that moves the whole server, and never to plain HTTP.
                .filter(|to| to.path() == INFO && to.host_str().is_some())
                .filter(|to| to.scheme() == "https" || base.scheme() == "http");
            return Ok(match to {
                Some(mut to) => {
                    to.set_path("/");
                    to.set_query(None);
                    to.set_fragment(None);
                    let _ = to.set_username("");
                    let _ = to.set_password(None);
                    Reply::Redirect(to)
                }
                None => Reply::Other,
            });
        }
        if !response.status().is_success() {
            return Ok(Reply::Other);
        }
        let body = crate::http_util::read_capped(response, MAX_INFO_BYTES).await;
        Ok(body.map_or(Reply::Other, Reply::Body))
    }

    fn client(&self, trust: Trust<'_>) -> Result<Client, reqwest::Error> {
        let builder = Client::builder()
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none());
        let builder = match trust {
            Trust::System => builder.tls_certs_merge(self.public.iter().cloned()),
            Trust::Only(ca) => builder.tls_certs_only([ca.certificate()?]),
            Trust::Unchecked => builder.tls_danger_accept_invalid_certs(true),
        };
        match apply_proxy(builder, self.proxy) {
            Ok(builder) => builder.build(),
            Err(e) => {
                log::warn!("app-toolchest: probing without the proxy: {e}");
                Client::builder().timeout(TIMEOUT).build()
            }
        }
    }

    /// Why a request to `base` failed.
    fn refused(&self, base: &Url, e: &reqwest::Error) -> No {
        log::info!("app-toolchest: probe of {} failed: {e:?}", origin(base));
        let place = origin(base);
        let Some(why) = certificate_error(e) else {
            return No::Nothing;
        };
        No::Certificate(match why {
            CertificateError::Expired | CertificateError::ExpiredContext { .. } => {
                format!("The certificate of {place} has expired.")
            }
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
                format!("The certificate of {place} is for another name.")
            }
            CertificateError::UnknownIssuer => {
                format!("The certificate of {place} isn't signed by the authority it names.")
            }
            _ => format!("The certificate of {place} can't be checked."),
        })
    }
}

/// App Toolchest's own Caddy, or a proxy, says this while the manager is off.
fn away(base: &Url) -> No {
    No::Other(format!(
        "{} answers, but the server behind it doesn't. Check that App Toolchest is running.",
        origin(base)
    ))
}

fn not_it(base: &Url) -> No {
    let host = base.host_str().unwrap_or_default();
    // It answers to the one address it was set up with: a name, or with a port
    // for each app, maybe an IP address.
    let hint = match host.trim_matches(['[', ']']).parse::<std::net::IpAddr>() {
        Ok(ip) if !ip.is_loopback() => " Enter the address App Toolchest was set up with.",
        _ => "",
    };
    No::Other(format!(
        "The server at {} is not App Toolchest.{hint}",
        origin(base)
    ))
}

fn read(base: &Url, body: &[u8], ca: Option<OwnCa>) -> Result<AppToolchestProbe, No> {
    let info: Info = serde_json::from_slice(body).map_err(|_| not_it(base))?;
    if info.name != super::ENTRY_ID {
        return Err(not_it(base));
    }
    let mcp = Url::parse(&info.mcp_url)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
        .ok_or_else(|| {
            No::Other(format!(
                "App Toolchest at {} reports no usable MCP address.",
                origin(base)
            ))
        })?;
    Ok(AppToolchestProbe {
        version: info.version,
        other_address: (!same_host(&mcp, base)).then(|| origin(&mcp)),
        mcp_url: mcp.to_string(),
        toolchest_id: info.server_id.filter(|id| !id.is_empty()),
        certificate: ca.map(|ca| AppToolchestCertificate {
            ca_pem: ca.pem(),
            fingerprint: ca.fingerprint(),
            replaces: None,
        }),
    })
}

/// Whether a request failed because nobody here knows the authority, also
/// when this computer knows none at all.
fn unknown_authority(e: &reqwest::Error) -> bool {
    e.is_builder()
        || matches!(
            certificate_error(e),
            Some(CertificateError::UnknownIssuer | CertificateError::Other(_))
        )
}

/// What was wrong with a certificate, when that is why a request failed.
fn certificate_error(
    e: &(dyn std::error::Error + Send + Sync + 'static),
) -> Option<CertificateError> {
    let mut next: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(e) = next {
        if let Some(rustls::Error::InvalidCertificate(why)) = e.downcast_ref() {
            return Some(why.clone());
        }
        // An io::Error's source is its cause's source, not the cause, which
        // may be another io::Error.
        let cause = e.downcast_ref::<std::io::Error>();
        if let Some(cause) = cause.and_then(std::io::Error::get_ref) {
            return certificate_error(cause);
        }
        next = e.source();
    }
    None
}

/// The addresses to ask for what was typed, the likeliest first. Without a
/// page's path: a copied `/apps/notes` still finds the server. Without a
/// scheme both are asked, and without a port App Toolchest's own as well.
fn places(address: &str) -> Result<Vec<Url>, String> {
    let typed = address.trim();
    if typed.is_empty() {
        return Err("Enter the server's address.".into());
    }
    if typed.contains("://") {
        return Ok(vec![base_url(typed)?]);
    }
    let mut places = vec![
        base_url(&format!("https://{typed}"))?,
        base_url(&format!("http://{typed}"))?,
    ];
    let [secure, plain] = [&places[0], &places[1]];
    // `:443` and `:80` are dropped from one of the two, never from both.
    if secure.port().is_none() && plain.port().is_none() {
        for (scheme, port) in DEFAULT_PORTS {
            let mut at = base_url(&format!("{scheme}://{typed}"))?;
            let _ = at.set_port(Some(port));
            places.push(at);
        }
    }
    Ok(places)
}

fn base_url(full: &str) -> Result<Url, String> {
    crate::mcp::http::validate_url(full)?;
    let mut url = Url::parse(full).map_err(|e| format!("'{full}' is not an address: {e}"))?;
    url.set_path("/");
    url.set_query(None);
    url.set_fragment(None);
    let _ = url.set_username("");
    let _ = url.set_password(None);
    Ok(url)
}

/// The address asked, as the user knows it: without a scheme they left out.
fn shown(address: &str, places: &[Url]) -> String {
    match places {
        [one] => origin(one),
        _ => {
            let host = places[0].host_str().unwrap_or(address);
            match places[0].port().or(places[1].port()) {
                Some(port) => format!("{host}:{port}"),
                None => host.to_string(),
            }
        }
    }
}

/// Whether two addresses are on one host. `localhost` and `127.0.0.1` are:
/// either way it is this computer, and the reported one is what's used.
fn same_host(a: &Url, b: &Url) -> bool {
    let loopback = |u: &Url| u.host_str().is_some_and(is_loopback_host);
    a.host_str() == b.host_str() || (loopback(a) && loopback(b))
}

/// `http://host:port`, as an address is shown.
fn origin(url: &Url) -> String {
    url.origin().ascii_serialization()
}

#[cfg(test)]
#[path = "detect_tests.rs"]
mod tests;
