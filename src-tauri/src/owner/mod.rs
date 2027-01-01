//! The owner API: the owner's own devices driving their Code sessions over
//! HTTP (plan/archive/remote-api phase 3). Off unless Settings → Remote control turns
//! it on. Its state and server live in `haruspex_services::owner`; this wires
//! them to the app's window, folders and managed state.

pub mod commands;
pub mod host_rpc;

pub use haruspex_services::owner::api::*;
#[cfg(test)]
pub use haruspex_services::owner::pairing;
pub use haruspex_services::owner::{clients, identity, media, server, speech, tls, trust, voice};
use media::DataMedia;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::broadcast;

use crate::engine::{EngineHub, EVENT_ENABLED};
use haruspex_core::http_api::{SpaAssets, SpaDir};
use server::{BoxFuture, Dispatch};

/// The web client the owner API serves: the SvelteKit build Tauri embeds in
/// the binary (`frontendDist`), or in a dev build, which embeds nothing, the
/// `../build` that `npm run build` writes.
pub fn unified_spa(app: &AppHandle) -> Option<Arc<dyn SpaAssets>> {
    let files: HashSet<String> = app
        .asset_resolver()
        .iter()
        .map(|(key, _)| key.into_owned())
        .collect();
    if files.contains("/index.html") {
        return Some(Arc::new(EmbeddedSpa {
            app: app.clone(),
            files,
        }));
    }
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(|p| p.join("build"))
        .filter(|p| p.join("index.html").is_file());
    match dev {
        Some(dir) if cfg!(debug_assertions) => Some(Arc::new(SpaDir(dir))),
        _ => None,
    }
}

/// The web client embedded in the binary. Only the files it names are
/// served: Tauri's own resolver answers any other path with `index.html`.
struct EmbeddedSpa {
    app: AppHandle,
    /// Asset keys, as Tauri writes them: `/index.html`, `/_app/...`.
    files: HashSet<String>,
}

impl SpaAssets for EmbeddedSpa {
    fn read(&self, rel: &Path) -> Option<Vec<u8>> {
        let key = embedded_key(rel)?;
        if !self.files.contains(&key) {
            return None;
        }
        self.app.asset_resolver().get(key).map(|asset| asset.bytes)
    }
}

/// `rel` as an embedded asset's key: a leading `/` and forward slashes on
/// every platform.
fn embedded_key(rel: &Path) -> Option<String> {
    let mut key = String::new();
    for part in rel.components() {
        key.push('/');
        key.push_str(part.as_os_str().to_str()?);
    }
    Some(key)
}

/// The app's files for the owner API: the caches, notebook files, saved
/// voices and staged transfers (`haruspex_services::owner::media`).
pub fn data_media(app: &AppHandle) -> Result<DataMedia, String> {
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|e| format!("No cache folder: {e}"))?;
    Ok(DataMedia::new(
        app.state::<std::sync::Arc<haruspex_core::HaruspexCore>>()
            .scopes
            .clone(),
        cache,
    ))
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
        .with_prompts(
            app.state::<haruspex_core::http_api::WebInteractionDelegate>()
                .inner()
                .clone(),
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
            data_dir: crate::app_paths::data_dir(app).ok(),
        }))
        .with_voice(Arc::new(voice::EngineVoice::new(Arc::new(
            host_rpc::AppEnv(app.clone()),
        ))));
        if let Some(spa) = unified_spa(app) {
            state = state.with_spa_assets(spa);
        }
        state
    }

    fn dispatch(&self) -> Arc<dyn Dispatch> {
        Arc::new(AppDispatch(self.0.clone()))
    }

    /// Switch the engine to match the server, and tell every window if it changed.
    fn set_engine(&self, on: bool) {
        let hub = self.0.state::<EngineHub>();
        if hub.set_enabled(on) {
            let _ = self.0.emit(EVENT_ENABLED, hub.enabled());
        }
    }

    fn tasks(&self) -> Option<crate::tasks::BackgroundTasks> {
        self.0
            .try_state::<crate::tasks::BackgroundTasks>()
            .map(|t| t.inner().clone())
    }
}

#[cfg(test)]
mod tests {
    use super::embedded_key;
    use std::path::Path;

    #[test]
    fn an_embedded_key_has_a_leading_slash_and_forward_slashes() {
        assert_eq!(
            embedded_key(Path::new("index.html")).as_deref(),
            Some("/index.html")
        );
        let nested: std::path::PathBuf = ["_app", "immutable", "entry", "app.js"].iter().collect();
        assert_eq!(
            embedded_key(&nested).as_deref(),
            Some("/_app/immutable/entry/app.js")
        );
    }
}
