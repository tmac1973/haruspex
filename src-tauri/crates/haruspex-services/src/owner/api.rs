//! The owner API's state and its one HTTPS server: what Settings → Remote
//! control and Settings → Guest chat ask for, the devices, and starting,
//! restarting or stopping the server to match ([`reconcile`]). The app
//! wires it through an [`OwnerHost`]; a server builds its own.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::clients::{Clients, OwnerClient, Scope};
use super::forwarded::TrustedProxies;
use super::identity::InstanceIdentity;
use super::media::DataMedia;
use super::pairing::PairingCodes;
use super::server::{self, Dispatch, Running};
use super::tls;
use super::trust::{self, OwnerAccess, Trust};
use crate::db::InstanceDb;
use crate::sync_util::LockExt;

/// What [`reconcile`] needs from the program it runs in.
pub trait OwnerHost: Send + Sync {
    /// Core's guest and owner access settings.
    fn auth(&self) -> &haruspex_core::http_api::AuthConfig;
    /// The files the server hands out and takes in.
    fn media(&self) -> Result<DataMedia, String>;
    /// Core's HTTP API over `media`, with whatever the program adds (code,
    /// shell, host commands, speech, the web page).
    fn core_api(&self, media: Arc<DataMedia>) -> haruspex_core::http_api::HttpApiState;
    /// The engine's operations and events, for the owner routes.
    fn dispatch(&self) -> Arc<dyn Dispatch>;
    /// Turn the engine on or off to match the server.
    fn set_engine(&self, on: bool);
    /// The server's users, who sign in with a password. None in the
    /// desktop app, which never has users.
    fn users(&self) -> Option<Arc<super::users::Users>> {
        None
    }
    /// Background tasks, so a browser can play a finished render. None
    /// where nothing renders.
    fn tasks(&self) -> Option<crate::tasks::BackgroundTasks> {
        None
    }
}

/// Managed state: the running server, if any, and the devices.
pub struct OwnerApi {
    running: Mutex<Option<Running>>,
    /// An unreadable device file is kept as its error rather than replaced by
    /// an empty list, which the next save would write over every device.
    clients: Result<Arc<Clients>, String>,
    pairing: Arc<PairingCodes>,
    /// Who may connect without a token; changed in place, no restart.
    trust: Arc<Trust>,
    /// Where the HTTPS certificate is kept (`tls.rs`) when file-backed (tests).
    tls_path: Option<PathBuf>,
    /// Unified SQLite settings handle when DB-backed (production).
    db: Option<InstanceDb>,
    /// The running server's certificate: its fingerprint and PEM.
    served: Mutex<Option<(String, String)>>,
    /// Which Haruspex this is, for `/api/v1/health` (`identity.rs`).
    identity: Arc<InstanceIdentity>,
    /// Who guest chat lets in without its link ("These computers", "My
    /// whole network"); apart from Remote control's.
    guest_trust: Arc<Trust>,
    /// What Settings → Remote control and Settings → Guest chat last asked
    /// for: one server serves both ([`reconcile`]).
    pub wanted_owner: Mutex<Option<OwnerApiConfig>>,
    pub wanted_guest: Mutex<Option<GuestWanted>>,
    /// Whether the running server lets owners in.
    pub serving_owner: Mutex<bool>,
    /// One reconcile at a time: Remote control and guest chat both start it.
    pub reconciling: tokio::sync::Mutex<()>,
    /// A certificate and key of the server's own (`--cert`, `--key`), read
    /// at each start in place of the one Haruspex makes.
    own_certificate: Mutex<Option<(PathBuf, PathBuf)>>,
    /// Reverse proxies whose `X-Forwarded-For` is believed (`forwarded.rs`).
    trusted_proxies: Mutex<Arc<TrustedProxies>>,
    /// `/api/v1/metrics` (`metrics.rs`), when the server has a token for it.
    metrics: Mutex<Option<Arc<super::metrics::Metrics>>>,
    /// Whether turning guest chat on opens the port to every network. The
    /// desktop app's guests are on its LAN; a server's network is what its
    /// command line and Settings → Remote control say (it may sit behind a
    /// reverse proxy on loopback).
    guest_opens_network: std::sync::atomic::AtomicBool,
    /// Code's web preview on the owner API's origin (`crate::preview`).
    preview: Mutex<Option<crate::preview::PreviewServer>>,
}

/// What Settings → Guest chat asks of the server: the link's token, and who
/// gets in without it.
#[derive(Clone, PartialEq, Eq)]
pub struct GuestWanted {
    pub token: String,
    pub access: trust::OwnerAccess,
}

/// Says whether the token is set, never what it is: it is the guest link.
impl std::fmt::Debug for GuestWanted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GuestWanted")
            .field("token", &crate::text_util::redacted(&self.token))
            .field("access", &self.access)
            .finish()
    }
}

/// Guest chat's "These computers" / "My whole network" for core
/// (`haruspex_core::http_api::GuestTrust`): a trusted address, and a request
/// that names this computer.
pub struct GuestTrustCheck {
    pub trust: Arc<Trust>,
    pub own_name: Option<String>,
}

impl haruspex_core::http_api::GuestTrust for GuestTrustCheck {
    fn trusted(&self, peer_ip: std::net::IpAddr, headers: &axum::http::HeaderMap) -> bool {
        if !self.trust.trusts_cached(peer_ip) {
            return false;
        }
        let host = headers
            .get(axum::http::header::HOST)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        trust::host_is_ours(
            host,
            self.own_name.as_deref(),
            self.trust.access().extra_host.as_deref(),
        )
    }
}

impl OwnerApi {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn load(dir: Option<PathBuf>) -> Self {
        let tls_path = dir.as_ref().map(|d| d.join("owner-tls.json"));
        let identity = Arc::new(InstanceIdentity::load(
            dir.as_ref().map(|d| d.join("instance-id")).as_deref(),
        ));
        let clients = match dir {
            Some(dir) => Clients::load(dir.join("owner-clients.json")).map(Arc::new),
            None => Err("no app data folder for the device list".into()),
        };
        if let Err(e) = &clients {
            log::error!("[owner] devices unavailable: {e}");
        }
        OwnerApi {
            running: Mutex::new(None),
            clients,
            pairing: Arc::new(PairingCodes::default()),
            trust: Arc::new(Trust::default()),
            tls_path,
            db: None,
            served: Mutex::new(None),
            identity,
            guest_trust: Arc::new(Trust::default()),
            wanted_owner: Mutex::new(None),
            wanted_guest: Mutex::new(None),
            serving_owner: Mutex::new(false),
            reconciling: tokio::sync::Mutex::new(()),
            own_certificate: Mutex::new(None),
            trusted_proxies: Mutex::new(Arc::default()),
            metrics: Mutex::new(None),
            guest_opens_network: std::sync::atomic::AtomicBool::new(true),
            preview: Mutex::new(None),
        }
    }

    pub fn from_db(db: InstanceDb) -> Self {
        let identity = Arc::new(InstanceIdentity::load_from_db(&db));
        let clients = Clients::load_from_db(db.clone()).map(Arc::new);
        if let Err(e) = &clients {
            log::error!("[owner] devices unavailable: {e}");
        }
        OwnerApi {
            running: Mutex::new(None),
            clients,
            pairing: Arc::new(PairingCodes::default()),
            trust: Arc::new(Trust::default()),
            tls_path: None,
            db: Some(db),
            served: Mutex::new(None),
            identity,
            guest_trust: Arc::new(Trust::default()),
            wanted_owner: Mutex::new(None),
            wanted_guest: Mutex::new(None),
            serving_owner: Mutex::new(false),
            reconciling: tokio::sync::Mutex::new(()),
            own_certificate: Mutex::new(None),
            trusted_proxies: Mutex::new(Arc::default()),
            metrics: Mutex::new(None),
            guest_opens_network: std::sync::atomic::AtomicBool::new(true),
            preview: Mutex::new(None),
        }
    }

    pub fn identity(&self) -> Arc<InstanceIdentity> {
        self.identity.clone()
    }

    /// Who guest chat lets in without its link.
    pub fn guest_trust(&self) -> Arc<Trust> {
        self.guest_trust.clone()
    }

    /// Who Remote control lets in without a token.
    pub fn trust(&self) -> Arc<Trust> {
        self.trust.clone()
    }

    pub fn clients(&self) -> Result<Arc<Clients>, String> {
        self.clients.clone()
    }

    /// The HTTPS certificate to serve: the kept one, or a new one when it no
    /// longer covers this computer's names (plus `extra_hosts`). Guest chat
    /// serves the same one, so a browser that has accepted it for one server
    /// sees the same fingerprint on the other; each server passes both link
    /// addresses, or starting one would drop the other's name.
    pub fn certificate(&self, extra_hosts: &[&str]) -> Result<tls::Identity, String> {
        if let Some((cert, key)) = self.own_certificate.lock_or_recover().clone() {
            return tls::from_files(&cert, &key);
        }
        let hostname = trust::system_hostname();
        let names = tls::names_for(hostname.as_deref(), extra_hosts);
        let mut ips: Vec<std::net::IpAddr> = vec![
            std::net::Ipv4Addr::LOCALHOST.into(),
            std::net::Ipv6Addr::LOCALHOST.into(),
        ];
        ips.extend(crate::net_auth::lan_address());
        if let Some(db) = &self.db {
            return tls::load_or_create_from_db(db, &names, &ips);
        }
        let path = self
            .tls_path
            .as_deref()
            .ok_or("no app data folder for the HTTPS certificate")?;
        tls::load_or_create(path, &names, &ips)
    }

    /// Serve HTTPS with this certificate (PEM, the chain after it) and key
    /// from now on, in place of the one Haruspex makes. Both are read again
    /// at each restart of the listener, so a renewed one is picked up then.
    pub fn use_certificate_files(&self, cert: PathBuf, key: PathBuf) {
        *self.own_certificate.lock_or_recover() = Some((cert, key));
    }

    /// Believe `X-Forwarded-For` from these proxies, from the next start.
    pub fn set_trusted_proxies(&self, proxies: TrustedProxies) {
        *self.trusted_proxies.lock_or_recover() = Arc::new(proxies);
    }

    /// Serve `/api/v1/metrics` from the next start.
    /// Keep the network what Remote control says while guest chat is on,
    /// rather than every network ([`reconcile`]).
    pub fn set_guest_opens_network(&self, opens: bool) {
        self.guest_opens_network
            .store(opens, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn set_metrics(&self, metrics: Arc<super::metrics::Metrics>) {
        *self.metrics.lock_or_recover() = Some(metrics);
    }

    /// Serve Code's web preview at `/preview/` from the next start.
    pub fn set_preview(&self, preview: crate::preview::PreviewServer) {
        *self.preview.lock_or_recover() = Some(preview);
    }

    /// Stop the HTTPS listener and flush any pending device updates on app exit
    /// so the port is released immediately rather than lingering across restarts.
    pub async fn shutdown(&self) {
        let running = self.running.lock_or_recover().take();
        if let Some(r) = running {
            r.shutdown().await;
        }
        *self.served.lock_or_recover() = None;
        if let Ok(clients) = self.clients() {
            clients.flush();
        }
    }
}

/// What Settings → Remote control asks for.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct OwnerApiConfig {
    pub enabled: bool,
    pub port: u16,
    /// Listen on every network, not just this computer.
    pub bind_all: bool,
    /// Who may connect without a token.
    #[serde(default)]
    pub access: OwnerAccess,
}

#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct OwnerApiStatus {
    pub running: bool,
    pub port: Option<u16>,
    pub bind_all: bool,
    /// Where another device reaches it: this computer's network address when
    /// listening on all networks, else loopback.
    pub address: Option<String>,
    /// This computer's name on the LAN, which also opens the web page.
    pub hostname: Option<String>,
    /// The HTTPS certificate's SHA-256, as a browser shows it, while running.
    pub fingerprint: Option<String>,
    /// The certificate itself (PEM), for a script to trust it.
    pub certificate: Option<String>,
    /// The port is the server's command line's (`--port`), which wins over
    /// Settings → Remote control's. Never on the desktop.
    #[serde(default)]
    pub fixed_port: bool,
    /// Every network is the command line's (`--bind-all`). Never on the
    /// desktop.
    #[serde(default)]
    pub fixed_bind_all: bool,
}

/// A new device and its token, which is never shown again, with a one-time
/// code that pairs a browser with it (`/#pair=<code>`, for 10 minutes).
#[derive(Clone, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CreatedOwnerClient {
    pub client: OwnerClient,
    pub token: String,
    pub pair_code: String,
}

/// Says whether the token and code are set, never what they are: either one
/// lets a browser in.
impl std::fmt::Debug for CreatedOwnerClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatedOwnerClient")
            .field("client", &self.client)
            .field("token", &crate::text_util::redacted(&self.token))
            .field("pair_code", &crate::text_util::redacted(&self.pair_code))
            .finish()
    }
}

/// What Settings → Remote control shows: running, where, and the certificate.
pub fn status(api: &OwnerApi) -> OwnerApiStatus {
    // Copied out first: one lock, released before the other is taken.
    let served = api.served.lock_or_recover().clone();
    let running = api.running.lock_or_recover();
    match running.as_ref() {
        Some(r) => OwnerApiStatus {
            running: true,
            fingerprint: served.as_ref().map(|s| s.0.clone()),
            certificate: served.map(|s| s.1),
            port: Some(r.port),
            bind_all: r.bind_all,
            hostname: trust::system_hostname(),
            address: Some(if r.bind_all {
                crate::net_auth::lan_address()
                    .map(|ip| ip.to_string())
                    .unwrap_or_else(|| "127.0.0.1".into())
            } else {
                "127.0.0.1".into()
            }),
            fixed_port: false,
            fixed_bind_all: false,
        },
        None => OwnerApiStatus {
            running: false,
            port: None,
            bind_all: false,
            address: None,
            hostname: trust::system_hostname(),
            fingerprint: None,
            certificate: None,
            fixed_port: false,
            fixed_bind_all: false,
        },
    }
}

/// The port the server listens on until Settings → Remote control names
/// another (`ownerApiPort`); guest chat shares it.
pub const DEFAULT_PORT: u16 = 8788;

/// Start, restart or stop the one HTTPS server to serve what Settings →
/// Remote control ([`OwnerApi::wanted_owner`]) and Settings → Guest chat
/// ([`OwnerApi::wanted_guest`]) ask for now:
///
/// - running while either is on, on Remote control's port;
/// - on every network when guest chat is on (unless
///   [`OwnerApi::set_guest_opens_network`] says not), or Remote control asks;
/// - letting owners in only while Remote control is on;
/// - guest chat's link and trust handed to core (`http_api::guests`).
///
/// Changes that need no restart (who's trusted, the link's token, whether
/// owners may come from other computers) are made in place, and end only the
/// access they take away.
pub async fn reconcile(api: &OwnerApi, host: &dyn OwnerHost) -> Result<OwnerApiStatus, String> {
    let _one_at_a_time = api.reconciling.lock().await;
    let owner = api.wanted_owner.lock_or_recover().clone();
    let guest = api.wanted_guest.lock_or_recover().clone();
    let owner_on = owner.as_ref().is_some_and(|c| c.enabled);

    // Remote control asked for this computer only: owners stay local even
    // while guest chat opens the port to the network. Every route reads it
    // at each request, so no restart cuts the guests off.
    let owners_anywhere = owner.as_ref().is_some_and(|c| c.enabled && c.bind_all);
    host.auth().set_owner_local_only(!owners_anywhere);
    let guests = host.auth().guests();
    guests.set_link(guest.as_ref().map(|g| g.token.clone()));

    // A trusted computer named by its hostname is found before its first
    // visit, not on it, and one that stays allowed isn't cut off meanwhile.
    tokio::join!(
        async {
            match &owner {
                Some(c) if c.enabled => api.trust.look_up_and_set(c.access.clone()).await,
                Some(c) => api.trust.set(c.access.clone()),
                None => {}
            }
        },
        async {
            if let Some(g) = &guest {
                api.guest_trust.look_up_and_set(g.access.clone()).await;
            }
        }
    );
    match &guest {
        Some(_) => {
            guests.set_trust(Some(Arc::new(GuestTrustCheck {
                trust: api.guest_trust.clone(),
                own_name: trust::system_hostname(),
            })));
        }
        None => guests.set_trust(None),
    }

    let enabled = owner_on || guest.is_some();
    let port = owner.as_ref().map_or(DEFAULT_PORT, |c| c.port);
    let bind_all = every_network(
        owner.as_ref(),
        guest.is_some(),
        api.guest_opens_network
            .load(std::sync::atomic::Ordering::Relaxed),
    );
    let identity = if enabled {
        let owner_host = owner
            .as_ref()
            .filter(|c| c.enabled)
            .and_then(|c| c.access.extra_host.clone());
        let guest_host = guest.as_ref().and_then(|g| g.access.extra_host.clone());
        let extras: Vec<&str> = [&owner_host, &guest_host]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        Some(api.certificate(&extras)?)
    } else {
        None
    };
    {
        let running = api.running.lock_or_recover();
        if let Some(r) = running.as_ref() {
            let same_cert = identity.as_ref().map(|i| &i.fingerprint)
                == api.served.lock_or_recover().as_ref().map(|s| &s.0);
            if enabled
                && r.port == port
                && r.bind_all == bind_all
                && same_cert
                && *api.serving_owner.lock_or_recover() == owner_on
            {
                drop(running);
                return Ok(status(api));
            }
        }
    }
    // Taken out of the lock first: waiting for the port to come free can't
    // hold it.
    let previous = api.running.lock_or_recover().take();
    if let Some(r) = previous {
        r.shutdown().await;
    }
    let Some(identity) = identity else {
        *api.served.lock_or_recover() = None;
        *api.serving_owner.lock_or_recover() = false;
        if let Ok(clients) = api.clients() {
            clients.flush();
        }
        host.set_engine(false);
        return Ok(status(api));
    };
    let tls = tls::server_config(&identity)?;
    let media = Arc::new(host.media()?);
    let core_api_state = host.core_api(media.clone());
    let services = server::Services {
        dispatch: host.dispatch(),
        images: media.clone(),
        audio: media,
        clients: api.clients()?,
        pairing: api.pairing.clone(),
        web_root: None,
        trust: api.trust.clone(),
        identity: api.identity(),
        core_api: Some(core_api_state),
        owner_access: owner_on,
        users: host.users(),
        trusted_proxies: api.trusted_proxies.lock_or_recover().clone(),
        metrics: api.metrics.lock_or_recover().clone(),
        preview: api.preview.lock_or_recover().clone(),
        tasks: host.tasks(),
    };
    let running = server::start(services, port, bind_all, tls).await?;
    let mut trusts = Vec::new();
    if owner_on {
        trusts.push(api.trust.clone());
    }
    // Always: guest chat may be turned on without a restart.
    trusts.push(api.guest_trust.clone());
    tokio::spawn(trust::keep_looking_up(trusts, running.stopping()));
    *api.running.lock_or_recover() = Some(running);
    *api.served.lock_or_recover() = Some((identity.fingerprint, identity.cert_pem));
    *api.serving_owner.lock_or_recover() = owner_on;
    host.set_engine(owner_on);
    Ok(status(api))
}

/// Whether the server listens on every network: when Remote control asks,
/// or when guest chat is on and `guest_opens` lets it open the port.
fn every_network(owner: Option<&OwnerApiConfig>, guest_on: bool, guest_opens: bool) -> bool {
    (guest_on && guest_opens) || owner.is_some_and(|c| c.enabled && c.bind_all)
}

/// Add a device, belonging to `user_id` on a server with users.
pub fn create_client(
    api: &OwnerApi,
    name: &str,
    scopes: &[Scope],
    user_id: Option<&str>,
) -> Result<CreatedOwnerClient, String> {
    let (client, token) = api.clients()?.create(name, scopes, user_id)?;
    let pair_code = api.pairing.issue(&token)?;
    Ok(CreatedOwnerClient {
        client,
        token,
        pair_code,
    })
}

pub fn pair_client(api: &OwnerApi, id: &str) -> Result<CreatedOwnerClient, String> {
    let (client, token) = api.clients()?.rotate(id)?;
    let pair_code = api.pairing.issue(&token)?;
    Ok(CreatedOwnerClient {
        client,
        token,
        pair_code,
    })
}

pub fn revoke_client(api: &OwnerApi, id: &str) -> Result<bool, String> {
    api.clients()?.revoke(id)
}

/// `debug.tail`'s lines with every secret blanked, as `agent-debug.log` is
/// (`app_log.rs`), and each URL's query dropped, as a report's are
/// (`feedback.rs`): a signed link's token can go by any name.
pub fn redact_tail(answer: &mut Value, known: &[String]) {
    let Some(lines) = answer.get_mut("lines").and_then(Value::as_array_mut) else {
        return;
    };
    for entry in lines {
        if let Some(line) = entry.get_mut("line") {
            if let Some(text) = line.as_str() {
                let text = crate::text_util::redact_secrets(text, known);
                *line = Value::String(crate::text_util::strip_url_queries(&text));
            }
        }
    }
}

#[cfg(test)]
mod tail_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn guest_chat_opens_the_network_only_where_it_may() {
        let local = OwnerApiConfig {
            enabled: true,
            port: DEFAULT_PORT,
            bind_all: false,
            access: OwnerAccess::default(),
        };
        // The desktop app: guests are on its network.
        assert!(every_network(Some(&local), true, true));
        assert!(!every_network(Some(&local), false, true));
        // A server on loopback behind a proxy stays there.
        assert!(!every_network(Some(&local), true, false));
        let all = OwnerApiConfig {
            bind_all: true,
            ..local
        };
        assert!(every_network(Some(&all), true, false));
        assert!(every_network(None, true, true));
    }

    #[test]
    fn a_tail_drops_each_urls_query_whatever_its_token_is_called() {
        let mut answer = json!({
            "lines": [
                { "seq": 1, "line": "GET https://cdn.example.com/a.png?X-Amz-Signature=deadbeef ok" },
                { "seq": 2, "line": "(\"http://gpu.lan:8188/view?filename=x&sig=1\") done" }
            ]
        });
        redact_tail(&mut answer, &[]);
        assert_eq!(
            answer["lines"][0]["line"],
            "GET https://cdn.example.com/a.png ok"
        );
        assert_eq!(
            answer["lines"][1]["line"],
            "(\"http://gpu.lan:8188/view\") done"
        );
    }

    #[test]
    fn a_tail_leaves_with_its_secrets_blanked() {
        let mut answer = json!({
            "window": "main",
            "lines": [
                { "seq": 1, "line": "[api] POST with key sk-live-abcdef123456" },
                { "seq": 2, "line": "Authorization: Bearer hsx_0123456789abcdef" },
                { "seq": 3, "line": "[agent] nothing secret here" }
            ],
            "next": 3
        });
        redact_tail(&mut answer, &["sk-live-abcdef123456".to_string()]);
        let lines: Vec<&str> = answer["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["line"].as_str().unwrap())
            .collect();
        assert!(!lines[0].contains("sk-live-abcdef123456"));
        assert!(!lines[1].contains("hsx_0123456789abcdef"));
        assert_eq!(lines[2], "[agent] nothing secret here");
        assert_eq!(answer["lines"][0]["seq"], 1);
    }
}

// The app's `owner_api_apply` and command wrappers need a running Tauri
// app, which the tests can't build: they test what the commands call instead — `status`, the device functions, and the
// certificate whose fingerprint decides whether `owner_api_apply` restarts.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::owner::server::{Audio, BoxFuture, Dispatch, Images, StoredImage};
    use crate::test_util::{temp_dir, TestDir};
    use serde_json::Value;
    use std::path::PathBuf;
    use tokio::sync::broadcast;

    const NO_DEVICE_FOLDER: &str = "no app data folder for the device list";

    #[test]
    fn guest_wanted_debug_hides_the_token() {
        let wanted = GuestWanted {
            token: "guest-link-secret".into(),
            access: trust::OwnerAccess::default(),
        };
        let dbg = format!("{wanted:?}");
        assert!(!dbg.contains("guest-link-secret"), "{dbg}");
        assert!(dbg.contains("<redacted>"), "{dbg}");
    }

    struct Nothing;

    impl Dispatch for Nothing {
        fn op(&self, _op: Value) -> BoxFuture<Result<Value, String>> {
            Box::pin(async { Err("no engine".into()) })
        }
        fn subscribe(&self) -> broadcast::Receiver<Value> {
            broadcast::channel(1).1
        }
    }

    impl Images for Nothing {
        fn lookup(&self, _: Option<&str>, _urls: &[String]) -> Vec<(String, crate::db::ImageRow)> {
            Vec::new()
        }
        fn bytes(&self, _: Option<&str>, _hash: &str) -> Option<(String, Vec<u8>)> {
            None
        }
        fn store(&self, _: Option<&str>, _bytes: Vec<u8>) -> Result<StoredImage, String> {
            Err("no images".into())
        }
    }

    impl Audio for Nothing {
        fn file(&self, _: Option<&str>, _hash: &str) -> Option<(String, PathBuf)> {
            None
        }
    }

    fn api_in(dir: &TestDir) -> OwnerApi {
        OwnerApi::load(Some(dir.to_path_buf()))
    }

    fn a_scope() -> [Scope; 1] {
        [Scope::ALL[0]]
    }

    #[test]
    fn a_stopped_api_reports_nothing_to_connect_to() {
        let s = status(&OwnerApi::load(None));
        assert!(!s.running);
        assert_eq!(s.port, None);
        assert!(!s.bind_all);
        assert_eq!(s.address, None);
        assert_eq!(s.fingerprint, None);
        assert_eq!(s.certificate, None);
    }

    #[test]
    fn a_certificate_left_from_a_stopped_server_is_not_reported() {
        let api = OwnerApi::load(None);
        *api.served.lock_or_recover() = Some(("AB:CD".into(), "PEM".into()));
        let s = status(&api);
        assert!(!s.running);
        assert_eq!(s.fingerprint, None);
        assert_eq!(s.certificate, None);
    }

    #[tokio::test]
    async fn a_running_api_reports_its_port_address_and_certificate() {
        let dir = temp_dir("owner_status");
        let api = api_in(&dir);
        let identity = api.certificate(&[]).unwrap();
        let services = server::Services {
            dispatch: Arc::new(Nothing),
            images: Arc::new(Nothing),
            audio: Arc::new(Nothing),
            clients: api.clients().unwrap(),
            pairing: api.pairing.clone(),
            web_root: None,
            trust: api.trust.clone(),
            identity: api.identity(),
            core_api: None,
            owner_access: true,
            users: None,
            trusted_proxies: Default::default(),
            metrics: None,
            preview: None,
            tasks: None,
        };
        let tls = crate::owner::tls::server_config(&identity).unwrap();
        let running = server::start(services, 0, false, tls).await.unwrap();
        let port = running.port;
        *api.running.lock_or_recover() = Some(running);
        *api.served.lock_or_recover() =
            Some((identity.fingerprint.clone(), identity.cert_pem.clone()));

        let s = status(&api);
        assert!(s.running);
        assert_eq!(s.port, Some(port));
        assert!(!s.bind_all);
        assert_eq!(s.address.as_deref(), Some("127.0.0.1"));
        assert_eq!(s.fingerprint, Some(identity.fingerprint));
        assert_eq!(s.certificate, Some(identity.cert_pem));

        let r = api.running.lock_or_recover().take().unwrap();
        r.shutdown().await;
    }

    #[test]
    fn without_a_data_folder_there_is_no_certificate() {
        let err = OwnerApi::load(None).certificate(&[]).unwrap_err();
        assert!(err.contains("HTTPS certificate"), "{err}");
    }

    #[test]
    fn the_kept_certificate_is_reused_until_a_new_name_needs_one() {
        let dir = temp_dir("owner_cert");
        let api = api_in(&dir);
        let first = api.certificate(&[]).unwrap();
        // Same names: the same certificate, so `owner_api_apply` doesn't restart.
        assert_eq!(api.certificate(&[]).unwrap().fingerprint, first.fingerprint);
        // A link address it doesn't cover yet: a new one, so it does.
        let wider = api.certificate(&["haruspex.example.test"]).unwrap();
        assert_ne!(wider.fingerprint, first.fingerprint);
        assert!(wider.names.iter().any(|n| n == "haruspex.example.test"));
    }

    #[test]
    fn without_a_data_folder_every_device_command_says_why() {
        let api = OwnerApi::load(None);
        assert_eq!(
            create_client(&api, "Phone", &a_scope(), None).unwrap_err(),
            NO_DEVICE_FOLDER
        );
        assert_eq!(pair_client(&api, "abc").unwrap_err(), NO_DEVICE_FOLDER);
        assert_eq!(revoke_client(&api, "abc").unwrap_err(), NO_DEVICE_FOLDER);
    }

    #[test]
    fn an_unreadable_device_file_is_an_error_and_is_left_alone() {
        let dir = temp_dir("owner_bad_clients");
        let file = dir.join("owner-clients.json");
        std::fs::write(&file, b"{ not json").unwrap();
        let api = api_in(&dir);
        let err = create_client(&api, "Phone", &a_scope(), None).unwrap_err();
        assert!(err.contains("owner-clients.json"), "{err}");
        assert!(revoke_client(&api, "abc").is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"{ not json");
    }

    #[test]
    fn a_device_is_refused_without_a_name_or_a_permission() {
        let dir = temp_dir("owner_refuse");
        let api = api_in(&dir);
        assert!(create_client(&api, "  ", &a_scope(), None).is_err());
        assert!(create_client(&api, "Phone", &[], None).is_err());
        assert!(api.clients().unwrap().list().is_empty());
    }

    #[test]
    fn a_new_device_gets_a_code_that_pairs_a_browser_with_its_token() {
        let dir = temp_dir("owner_create");
        let api = api_in(&dir);
        let made = create_client(&api, "Phone", &a_scope(), None).unwrap();
        assert_eq!(made.client.name, "Phone");
        assert_eq!(
            api.pairing.redeem(&made.pair_code),
            Some(made.token.clone())
        );
        let clients = api.clients().unwrap();
        assert_eq!(
            clients.authenticate(&made.token).map(|c| c.id),
            Some(made.client.id.clone())
        );
        // Kept on disk: a fresh load still knows it.
        assert_eq!(api_in(&dir).clients().unwrap().list().len(), 1);
    }

    #[test]
    fn pairing_again_replaces_the_token() {
        let dir = temp_dir("owner_pair");
        let api = api_in(&dir);
        let made = create_client(&api, "Phone", &a_scope(), None).unwrap();
        let again = pair_client(&api, &made.client.id).unwrap();
        assert_ne!(again.token, made.token);
        assert_eq!(
            api.pairing.redeem(&again.pair_code),
            Some(again.token.clone())
        );
        let clients = api.clients().unwrap();
        assert!(clients.authenticate(&made.token).is_none());
        assert!(clients.authenticate(&again.token).is_some());
    }

    #[test]
    fn pairing_an_unknown_device_is_an_error() {
        let dir = temp_dir("owner_pair_unknown");
        let api = api_in(&dir);
        assert_eq!(pair_client(&api, "nope").unwrap_err(), "no such device");
    }

    #[test]
    fn revoking_ends_the_token_and_says_whether_there_was_a_device() {
        let dir = temp_dir("owner_revoke");
        let api = api_in(&dir);
        let made = create_client(&api, "Phone", &a_scope(), None).unwrap();
        assert_eq!(revoke_client(&api, "nope"), Ok(false));
        assert_eq!(revoke_client(&api, &made.client.id), Ok(true));
        assert!(api.clients().unwrap().authenticate(&made.token).is_none());
        assert_eq!(revoke_client(&api, &made.client.id), Ok(false));
    }

    #[test]
    fn a_created_device_never_shows_its_token_in_a_log() {
        let dir = temp_dir("owner_debug");
        let api = api_in(&dir);
        let made = create_client(&api, "Phone", &a_scope(), None).unwrap();
        let shown = format!("{made:?}");
        assert!(!shown.contains(&made.token));
        assert!(!shown.contains(&made.pair_code));
    }
}
