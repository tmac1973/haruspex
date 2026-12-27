//! The desktop's own commands for a browser live in
//! `haruspex_services::owner::host_rpc`; this is the environment they run
//! on in the app, built from its managed state.

use std::path::PathBuf;
use std::sync::Arc;

pub use haruspex_services::owner::host_rpc::*;

use haruspex_core::models::DownloadProgress;
use tauri::{AppHandle, Manager};

use crate::db::InstanceDb;
use crate::host_tools::media::MediaHost;
use crate::image_engine::{EngineHost, ImageEngine};
use crate::integrations::mcp::core_bridge::SupervisorMcpBridge;
use crate::integrations::mcp::{McpInstaller, McpSupervisor};
use crate::models::ModelManager;
use crate::proxy::WebHandles;
use crate::server::LlamaServer;
use crate::tasks::BackgroundTasks;

/// The host RPC's environment in the desktop app.
pub struct AppEnv(pub AppHandle);

/// The host RPC for the app's owner API.
pub fn app_host_rpc(app: &AppHandle) -> EnvHostRpc {
    EnvHostRpc(Arc::new(AppEnv(app.clone())))
}

impl HostRpcEnv for AppEnv {
    fn db(&self) -> &InstanceDb {
        self.0.state::<InstanceDb>().inner()
    }
    fn scopes(&self) -> &haruspex_core::scope::UserScopes {
        &self
            .0
            .state::<Arc<haruspex_core::HaruspexCore>>()
            .inner()
            .scopes
    }
    fn models(&self) -> &ModelManager {
        self.0.state::<ModelManager>().inner()
    }
    fn llama(&self) -> &LlamaServer {
        self.0.state::<LlamaServer>().inner()
    }
    fn llama_host(&self) -> crate::server::Host {
        crate::server::llama_host(&self.0)
    }
    fn image_engine(&self) -> &ImageEngine {
        self.0.state::<ImageEngine>().inner()
    }
    fn engine_host(&self) -> EngineHost {
        crate::image_engine::engine_host(&self.0)
    }
    fn speech_to_text(&self) -> &crate::stt::SpeechToText {
        self.0.state::<crate::stt::SpeechToText>().inner()
    }
    fn pocket_tts(&self) -> &crate::pocket_tts::PocketTts {
        self.0.state::<crate::pocket_tts::PocketTts>().inner()
    }
    fn web(&self) -> &WebHandles {
        self.0.state::<WebHandles>().inner()
    }
    fn mcp(&self) -> &McpSupervisor {
        self.0.state::<McpSupervisor>().inner()
    }
    fn mcp_installer(&self) -> &McpInstaller {
        self.0.state::<McpInstaller>().inner()
    }
    fn mcp_bridge(&self) -> Arc<SupervisorMcpBridge> {
        self.0.state::<Arc<SupervisorMcpBridge>>().inner().clone()
    }
    fn events(&self) -> haruspex_core::events::EventBus {
        self.0
            .state::<Arc<haruspex_core::HaruspexCore>>()
            .events
            .clone()
    }
    fn chat_turns(&self) -> &Arc<haruspex_core::chat::ChatTurnService> {
        self.0
            .state::<Arc<haruspex_core::chat::ChatTurnService>>()
            .inner()
    }
    fn tasks(&self) -> Option<&BackgroundTasks> {
        self.0.try_state::<BackgroundTasks>().map(|s| s.inner())
    }
    fn media_host(&self) -> MediaHost {
        crate::host_tools::media::media_host(&self.0)
    }
    fn progress(&self) -> Arc<dyn Fn(DownloadProgress) + Send + Sync> {
        Arc::new(crate::models::progress(&self.0))
    }
    fn resource_dir(&self) -> Option<PathBuf> {
        self.0.path().resource_dir().ok()
    }
    fn data_dir(&self) -> Result<PathBuf, String> {
        crate::app_paths::data_dir(&self.0)
    }
    fn local_data_dir(&self) -> Result<PathBuf, String> {
        self.0
            .path()
            .app_local_data_dir()
            .map_err(|_| "no app data folder".to_string())
    }
    fn cache_dir(&self) -> Result<PathBuf, String> {
        self.0
            .path()
            .app_cache_dir()
            .map_err(|e| format!("No cache folder: {e}"))
    }
    fn audio_input_devices(&self) -> Result<Vec<String>, String> {
        crate::audio::list_audio_input_devices()
    }
    fn audio_output_devices(&self) -> Result<Vec<String>, String> {
        crate::audio::list_audio_output_devices()
    }
    fn preview(&self) -> Option<&haruspex_services::preview::PreviewServer> {
        self.0
            .try_state::<crate::preview::BrowserPreviews>()
            .map(|previews| &previews.inner().0)
    }
    fn pr(&self) -> Option<haruspex_services::code::github_pr::watch::PrHost> {
        // Managed in setup, before Remote control starts.
        self.0
            .try_state::<crate::code_tools::github_pr::PrApiFactory>()
            .map(|_| crate::code_tools::github_pr::watch::pr_host(&self.0))
    }
    fn code_bg(&self) -> &crate::code_tools::background::CodeBgManager {
        self.0
            .state::<crate::code_tools::background::CodeBgManager>()
            .inner()
    }
}
