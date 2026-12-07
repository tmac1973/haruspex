//! The owner API: the owner's own devices driving their Code sessions over
//! HTTP (plan/archive/remote-api phase 3). Off unless Settings → Remote control turns
//! it on. See `server.rs` for the wire, `clients.rs` for devices and tokens.

pub mod clients;
pub mod commands;
pub mod host_rpc;
pub mod identity;
pub mod pairing;
pub mod server;
pub mod speech;
pub mod staging;
pub mod tls;
pub mod tls_listen;
pub mod trust;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tauri::{AppHandle, Manager};
use tokio::sync::broadcast;

use crate::db::{Database, ImageRow};
use crate::engine::EngineHub;
use crate::image_cache::protocol;
use crate::sync_util::LockExt;
use clients::Clients;
use identity::InstanceIdentity;
use pairing::PairingCodes;
use server::{Audio, BoxFuture, Dispatch, Images, Running, StoredImage};
use trust::Trust;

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
    db: Option<crate::db::Database>,
    /// The running server's certificate: its fingerprint and PEM.
    served: Mutex<Option<(String, String)>>,
    /// Which Haruspex this is, for `/api/v1/health` (`identity.rs`).
    identity: Arc<InstanceIdentity>,
    /// Who guest chat lets in without its link ("These computers", "My
    /// whole network"); apart from Remote control's.
    guest_trust: Arc<Trust>,
    /// What Settings → Remote control and Settings → Guest chat last asked
    /// for: one server serves both (`commands::reconcile`).
    pub(crate) wanted_owner: Mutex<Option<commands::OwnerApiConfig>>,
    pub(crate) wanted_guest: Mutex<Option<GuestWanted>>,
    /// Whether the running server lets owners in.
    pub(crate) serving_owner: Mutex<bool>,
    /// One reconcile at a time: Remote control and guest chat both start it.
    pub(crate) reconciling: tokio::sync::Mutex<()>,
}

/// What Settings → Guest chat asks of the server: the link's token, and who
/// gets in without it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuestWanted {
    pub token: String,
    pub access: trust::OwnerAccess,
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
        }
    }

    pub fn from_db(db: crate::db::Database) -> Self {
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
        }
    }

    pub fn identity(&self) -> Arc<InstanceIdentity> {
        self.identity.clone()
    }

    /// Who guest chat lets in without its link.
    pub fn guest_trust(&self) -> Arc<Trust> {
        self.guest_trust.clone()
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

/// Where the unified SvelteKit SPA build lives: bundled `build/` resource, or
/// in a debug build `../build` from `npm run build` (falling back to `web_root`).
pub fn unified_spa_dir(app: &AppHandle) -> Option<PathBuf> {
    let has_index = |p: &PathBuf| p.join("index.html").is_file();
    let bundled = app.path().resource_dir().ok().map(|d| d.join("build"));
    if let Some(p) = bundled.filter(has_index) {
        return Some(p);
    }
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(|p| p.join("build"));
    if cfg!(debug_assertions) {
        if let Some(p) = dev.filter(has_index) {
            return Some(p);
        }
    }
    web_root(app)
}

/// Real media resolver backing `/api/v1/media/{images,audio,notebook-files,voices,staged}/{id}`
/// on `haruspex-core::http_api`.
pub struct AppCoreMedia(pub AppHandle);

impl haruspex_core::http_api::MediaResolver for AppCoreMedia {
    fn load_media(&self, kind: &str, id: &str) -> Option<(Vec<u8>, String)> {
        match kind {
            "images" => protocol::load(&self.0, id)
                .ok()
                .map(|(mime, bytes)| (bytes, mime)),
            "audio" => crate::audio_cache::protocol::locate(&self.0, id)
                .ok()
                .and_then(|(mime, path)| std::fs::read(path).ok().map(|b| (b, mime))),
            "notebook-files" => crate::notebook_files::protocol::load(&self.0, id)
                .ok()
                .map(|(mime, bytes)| (bytes, mime)),
            "voices" => crate::voices::voices_dir(&self.0)
                .and_then(|root| crate::voices::reference_path(&root, id))
                .ok()
                .and_then(|path| std::fs::read(path).ok())
                .map(|bytes| (bytes, "audio/wav".to_string())),
            "staged" => staging::dir(&self.0)
                .and_then(|dir| staging::path_in(&dir, id))
                .ok()
                .and_then(|path| std::fs::read(path).ok())
                .map(|bytes| (bytes, staging::mime_for(id).to_string())),
            _ => None,
        }
    }
}

/// Files a browser uploads to `/api/v1/upload/{kind}` on `haruspex-core::http_api`:
/// `notebook-file` keeps one for a picture or file card; `notebook-sheets`
/// reads a spreadsheet's sheets for an import; `staged` keeps one for a
/// host command to read next (`host_rpc.rs`).
pub struct AppUploads(pub AppHandle);

impl haruspex_core::http_api::UploadResolver for AppUploads {
    fn upload(
        &self,
        kind: &str,
        name: &str,
        mime: &str,
        bytes: Vec<u8>,
    ) -> Option<Result<serde_json::Value, String>> {
        match kind {
            "notebook-file" => Some(to_json(keep_notebook_file(&self.0, name, mime, &bytes))),
            "notebook-sheets" => Some(to_json(
                crate::notebook_files::transfer::read_sheets_from_bytes(bytes),
            )),
            "staged" => Some(to_json(
                staging::dir(&self.0)
                    .and_then(|dir| staging::put_in(&dir, name, &bytes))
                    .map(|id| serde_json::json!({ "id": id })),
            )),
            _ => None,
        }
    }
}

fn to_json<T: serde::Serialize>(v: Result<T, String>) -> Result<serde_json::Value, String> {
    v.and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string()))
}

fn keep_notebook_file(
    app: &AppHandle,
    name: &str,
    mime: &str,
    bytes: &[u8],
) -> Result<crate::notebook_files::StoredFile, String> {
    let dir = crate::notebook_files::dir(app)?;
    let hash = crate::notebook_files::store_bytes(&dir, bytes)?;
    let mime = if mime.trim().is_empty() {
        crate::notebook_files::mime_for_name(name).to_string()
    } else {
        mime.to_string()
    };
    Ok(crate::notebook_files::StoredFile {
        hash,
        name: name.to_string(),
        mime,
        size: bytes.len() as u64,
    })
}

/// Where the built web client is: the bundled `web-client/` resource, or in
/// a debug build the folder `npm run build:web` writes, so `tauri dev` serves
/// the latest build without bundling.
pub fn web_root(app: &AppHandle) -> Option<PathBuf> {
    let has_index = |p: &PathBuf| p.join("index.html").is_file();
    let bundled = app.path().resource_dir().ok().map(|d| d.join("web-client"));
    if let Some(p) = bundled.filter(has_index) {
        return Some(p);
    }
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web-client");
    (cfg!(debug_assertions) && has_index(&dev)).then_some(dev)
}

/// The engine, for the server: operations through the hub's routing, events
/// from its fan-out.
struct AppDispatch(AppHandle);

impl Dispatch for AppDispatch {
    fn op(&self, op: Value) -> BoxFuture<Result<Value, String>> {
        let app = self.0.clone();
        Box::pin(async move {
            let tail = op.get("type").and_then(Value::as_str) == Some("debug.tail");
            let mut answer = crate::engine::request(&app, op).await?;
            // The log's lines leave this computer as its file does: redacted.
            if tail {
                redact_tail(&mut answer, &crate::secrets::known_values());
            }
            Ok(answer)
        })
    }

    fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.0.state::<EngineHub>().subscribe()
    }
}

/// `debug.tail`'s lines with every secret blanked, as `agent-debug.log` is
/// (`app_log.rs`), and each URL's query dropped, as a report's are
/// (`feedback.rs`): a signed link's token can go by any name.
fn redact_tail(answer: &mut Value, known: &[String]) {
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

/// The audio cache, for the server's audio route.
struct AppAudio(AppHandle);

impl Audio for AppAudio {
    fn file(&self, hash: &str) -> Option<(String, PathBuf)> {
        crate::audio_cache::protocol::locate(&self.0, hash).ok()
    }
}

/// The image cache, for the server's image routes.
struct AppImages(AppHandle);

impl Images for AppImages {
    fn lookup(&self, urls: &[String]) -> Vec<(String, ImageRow)> {
        let db = self.0.state::<Database>();
        urls.iter()
            .filter_map(|url| {
                let row = match protocol::hash_from_url(url) {
                    Some(hash) => db.image_by_hash(&hash),
                    None => db.image_by_source_url(url),
                };
                row.ok().flatten().map(|row| (url.clone(), row))
            })
            .collect()
    }

    /// A cached picture, or else a notebook's kept file (its pictures and
    /// attachments) up to 25 MB.
    fn bytes(&self, hash: &str) -> Option<(String, Vec<u8>)> {
        protocol::load(&self.0, hash).ok().or_else(|| {
            crate::notebook_files::protocol::load(&self.0, hash)
                .ok()
                .filter(|(_, b)| b.len() <= crate::notebook_files::MAX_SHARED_BYTES)
        })
    }

    /// Kept as the app keeps a picture it drew: nothing was borrowed, and the
    /// message that carries it links it to its conversation.
    fn store(&self, bytes: Vec<u8>) -> Result<StoredImage, String> {
        let image = crate::image_cache::fetch::verify_bytes(bytes, "")?;
        if !crate::image_cache::fetch::is_accepted_mime(&image.mime) {
            return Err(format!(
                "{} can't be attached: send a PNG, JPEG, WebP or GIF",
                image.mime
            ));
        }
        let db = self.0.state::<Database>();
        let dir = crate::image_cache::cache_dir(&self.0)?;
        let hash = crate::image_cache::commands::store_generated(
            &db,
            &dir,
            &image.bytes,
            image.mime.clone(),
            image.width,
            image.height,
            None,
        )?;
        Ok(StoredImage {
            hash,
            mime: image.mime,
            width: image.width,
            height: image.height,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
