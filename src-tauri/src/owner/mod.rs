//! The owner API: the owner's own devices driving their Code sessions over
//! HTTP (plan/archive/remote-api phase 3). Off unless Settings → Remote control turns
//! it on. Its state and server live in `haruspex_services::owner`; this wires
//! them to the app's window, folders and managed state.

pub mod commands;
pub mod host_rpc;

pub use haruspex_services::owner::api::*;
#[cfg(test)]
pub use haruspex_services::owner::pairing;
pub use haruspex_services::owner::{clients, identity, media, server, speech, tls, trust};
use media::DataMedia;

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::broadcast;

use crate::db::Database;
use crate::engine::{EngineHub, EVENT_ENABLED};
use server::{BoxFuture, Dispatch};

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

/// The app's files for the owner API: the caches, notebook files, saved
/// voices and staged transfers (`haruspex_services::owner::media`).
pub fn data_media(app: &AppHandle) -> Result<DataMedia, String> {
    let paths = app.path();
    let data = paths
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data dir: {e}"))?;
    let cache = paths
        .app_cache_dir()
        .map_err(|e| format!("No cache folder: {e}"))?;
    Ok(DataMedia::new(
        app.state::<Database>().inner().clone(),
        app.state::<std::sync::Arc<haruspex_core::HaruspexCore>>()
            .scopes
            .clone(),
        data,
        cache,
    ))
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

/// The app as [`OwnerHost`]: its managed state, window and folders.
pub struct AppOwnerHost(pub AppHandle);

impl OwnerHost for AppOwnerHost {
    fn auth(&self) -> &haruspex_core::http_api::AuthConfig {
        self.0
            .state::<haruspex_core::http_api::AuthConfig>()
            .inner()
    }

    fn media(&self) -> Result<DataMedia, String> {
        data_media(&self.0)
    }

    fn core_api(&self, media: Arc<DataMedia>) -> haruspex_core::http_api::HttpApiState {
        let app = &self.0;
        let mut state = haruspex_core::http_api::HttpApiState::new(
            app.state::<Arc<haruspex_core::HaruspexCore>>()
                .inner()
                .clone(),
            app.state::<Arc<haruspex_core::chat::ChatTurnService>>()
                .inner()
                .clone(),
            app.state::<Arc<haruspex_core::jobs::JobRunner>>()
                .inner()
                .clone(),
            self.auth().clone(),
        )
        .with_code(
            app.state::<Arc<haruspex_core::code::CodeTurnService>>()
                .inner()
                .clone(),
        )
        .with_shell(
            app.state::<Arc<haruspex_core::shell::ShellTurnService>>()
                .inner()
                .clone(),
        )
        .with_shell_pty(Arc::new(
            crate::shell::remote_bridge::ShellPtyBridgeImpl::new(
                app.state::<crate::shell::ShellManager>().inner().clone(),
                crate::shell::shell_io(app),
            ),
        ))
        .with_media(media.clone())
        .with_uploads(media)
        .with_host_rpc(Arc::new(host_rpc::app_host_rpc(app)))
        .with_speech(Arc::new(speech::KokoSpeech {
            koko: app.state::<crate::tts::TtsEngine>().koko(),
            host: crate::sidecar_util::sidecar_host(app),
            data_dir: app.path().app_data_dir().ok(),
        }))
        .with_secure_cookies(true);
        if let Some(spa_dir) = unified_spa_dir(app) {
            state = state.with_spa_dir(spa_dir);
        }
        state
    }

    fn dispatch(&self) -> Arc<dyn Dispatch> {
        Arc::new(AppDispatch(self.0.clone()))
    }

    fn web_root(&self) -> Option<PathBuf> {
        web_root(&self.0)
    }

    /// Switch the engine to match the server, and tell every window if it changed.
    fn set_engine(&self, on: bool) {
        let hub = self.0.state::<EngineHub>();
        if hub.set_enabled(on) {
            let _ = self.0.emit(EVENT_ENABLED, hub.enabled());
        }
    }
}
