//! Everything the server keeps for its life, and the hosts the services
//! crate asks for: the owner API's ([`OwnerHost`]), the browser's host
//! commands ([`HostRpcEnv`]), llama-server's ([`LlamaHost`]) and the bundled
//! image engine's ([`LocalEngine`]). The desktop app builds the same things
//! from its managed state and window; a server has no window.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use haruspex_core::events::EventBus;
use haruspex_core::http_api::{AuthConfig, HttpApiState};
use haruspex_core::models::DownloadProgress;
use haruspex_services::app_toolchest::targets::{Deploy, UserFolders};
use haruspex_services::db::InstanceDb;
use haruspex_services::host_tools::media::image_local::LocalEngine;
use haruspex_services::host_tools::media::MediaHost;
use haruspex_services::image_engine::{EngineHost, ImageEngine, ImageEngineError};
use haruspex_services::mcp::McpSupervisor;
use haruspex_services::models::ModelManager;
use haruspex_services::owner::api::OwnerHost;
use haruspex_services::owner::host_rpc::{EnvHostRpc, HostRpcEnv};
use haruspex_services::owner::media::DataMedia;
use haruspex_services::owner::server::{BoxFuture, Dispatch};
use haruspex_services::owner::voice::EngineVoice;
use haruspex_services::pocket_tts::PocketTts;
use haruspex_services::proxy::WebHandles;
use haruspex_services::server::{Host, LlamaHost, LlamaServer};
use haruspex_services::sidecar_util::SidecarHost;
use haruspex_services::stt::SpeechToText;
use haruspex_services::tasks::BackgroundTasks;
use haruspex_services::tts::KokoServer;
use haruspex_services::video::tasks::VideoTasks;
use haruspex_services::video::transcribe::{FetchModel, Transcriber};
use haruspex_services::whisper::VideoWhisper;
use serde_json::Value;
use tokio::sync::broadcast;

/// Where the server keeps and finds things.
#[derive(Clone, Debug)]
pub struct Folders {
    /// The database, settings, caches' files, models and logs.
    pub data: PathBuf,
    /// Staged transfers, scratch and the encoder test.
    pub cache: PathBuf,
    /// The bundled sidecars and their libraries.
    pub resources: Option<PathBuf>,
    /// The built web client (`npm run build`), served at `/`.
    pub web: Option<PathBuf>,
    /// Where each user's own folder is made (`--workspaces`).
    pub workspaces: PathBuf,
}

/// The core and every service the server runs.
pub struct Server {
    pub folders: Folders,
    pub db: InstanceDb,
    pub events: EventBus,
    pub core: Arc<haruspex_core::HaruspexCore>,
    pub chat: Arc<haruspex_core::chat::ChatTurnService>,
    pub code: Arc<haruspex_core::code::CodeTurnService>,
    pub shell: Arc<haruspex_core::shell::ShellTurnService>,
    pub jobs: Arc<haruspex_core::jobs::JobRunner>,
    pub auth: AuthConfig,
    pub models: Arc<ModelManager>,
    pub llama: LlamaServer,
    pub image_engine: Arc<ImageEngine>,
    /// What a browser's push-to-talk is heard with.
    pub speech_to_text: SpeechToText,
    /// What speaks conversations.
    pub pocket_tts: PocketTts,
    /// The interactive shell tools' terminals.
    pub terminals: haruspex_services::shell::ShellManager,
    /// The cameras' ambient-log watchers.
    pub cameras: haruspex_services::camera::watcher::WatcherRegistry,
    /// Research by email's inbox watchers, each user's apart.
    pub email_watch: haruspex_services::email::watch::UserEmailWatches,
    /// `run_command`'s background processes.
    pub code_bg: haruspex_services::command_run::background::CodeBgManager,
    /// Follows the background commands Code turns watch, and gives each
    /// session its notice turn when one ends.
    pub bg_watch: haruspex_services::host_tools::command_watch::BgWatcher,
    /// Gives each chat and Code session its background tasks' notice turns.
    pub task_notices: haruspex_services::host_tools::task_notices::TaskNoticer,
    /// Polls the pull requests Code sessions are bound to.
    pub pr_watcher: Arc<haruspex_services::code::github_pr::watch::PrWatcher>,
    /// The PR watcher's and Auto-fix's GitHub clients.
    pub pr_factory: haruspex_services::code::github_pr::PrApiFactory,
    /// Runs a session's Auto-fix turn when its PR needs one.
    pub auto_fix: haruspex_services::code::github_pr::fixer::AutoFixer,
    pub video_whisper: VideoWhisper,
    pub koko: Arc<KokoServer>,
    pub web: WebHandles,
    pub mcp: McpSupervisor,
    /// Hands core the running MCP servers' tools.
    pub mcp_bridge: Arc<haruspex_services::mcp::core_bridge::SupervisorMcpBridge>,
    /// Installs MCP servers from a browser's Settings → MCP servers.
    pub mcp_installer: haruspex_services::mcp::McpInstaller,
    pub tasks: BackgroundTasks,
    pub video_tasks: VideoTasks,
    /// Code's web preview: `show_preview`'s pages, on the owner API's
    /// origin for a browser and on loopback for Playwright.
    pub preview: haruspex_services::preview::PreviewServer,
    /// Remote control, for an administrator's commands (`admin.rs`). Weak:
    /// Remote control's server holds this one.
    pub owner_api: std::sync::OnceLock<std::sync::Weak<haruspex_services::owner::api::OwnerApi>>,
    /// The command line's port and `--bind-all`, which win over Settings.
    pub cli_owner: std::sync::OnceLock<crate::options::CliOwner>,
}

impl Server {
    /// What App Toolchest's commands run over, for nobody in particular.
    pub fn deploy(&self) -> Deploy {
        Deploy {
            scopes: self.core.scopes.clone(),
            mcp: self.mcp.clone(),
            data_dir: self.folders.data.clone(),
            user: None,
            folders: UserFolders {
                workspaces: self.core.workspaces.clone(),
                hidden: vec![self.folders.data.clone(), self.folders.cache.clone()],
            },
        }
    }

    /// The Shell tab's live terminals for a browser, and the interactive
    /// shell tools' PTYs, on the server's terminals. Their output goes out as
    /// core events.
    pub fn shell_pty(&self) -> haruspex_services::shell::remote_bridge::ShellPtyBridgeImpl {
        let (events, resources) = (self.core.events.clone(), self.folders.resources.clone());
        haruspex_services::shell::remote_bridge::ShellPtyBridgeImpl::new(
            self.terminals.clone(),
            haruspex_services::shell::core_io(events.clone(), resources.clone()),
        )
        // A user's terminal's output is theirs.
        .with_user_io(move |user| {
            haruspex_services::shell::core_io(events.for_user(Some(user)), resources.clone())
        })
        // A confined terminal never sees the server's data; a host account
        // one keeps localhost's ssh key there.
        .with_hidden(vec![self.folders.data.clone()])
        .with_known_hosts(self.folders.data.join("ssh_known_hosts"))
    }

    pub fn sidecars(&self) -> SidecarHost {
        SidecarHost {
            resource_dir: self.folders.resources.clone(),
            registry: haruspex_services::orphans::registry_path_in(
                &self.folders.data,
                haruspex_services::orphans::SIDECARS,
            )
            .ok(),
        }
    }

    fn engine_host(&self) -> EngineHost {
        EngineHost {
            sidecars: self.sidecars(),
            local_data_dir: Some(self.folders.data.clone()),
        }
    }

    /// Downloads whisper base.en through Settings → Network's proxy.
    fn fetch_model(&self) -> FetchModel {
        let (db, models) = (self.db.clone(), self.models.clone());
        Arc::new(move || {
            let (db, models) = (db.clone(), models.clone());
            Box::pin(async move {
                let proxy = haruspex_services::owner::host_rpc::stored_proxy(&db);
                models.set_proxy(proxy).await;
                haruspex_services::models::whisper_base_ready(&models, &|_| {}).await
            })
        })
    }

    pub fn transcriber(&self) -> Transcriber {
        Transcriber {
            sidecars: self.sidecars(),
            whisper: self.video_whisper.clone(),
            models_dir: self.models.models_dir().to_path_buf(),
            fetch_model: self.fetch_model(),
        }
    }
}

/// A handle on the [`Server`] that the services' host traits hang on.
#[derive(Clone)]
pub struct ServerHost(pub Arc<Server>);

impl ServerHost {
    fn s(&self) -> &Server {
        &self.0
    }
}

impl HostRpcEnv for ServerHost {
    fn db(&self) -> &InstanceDb {
        &self.s().db
    }
    fn scopes(&self) -> &haruspex_core::scope::UserScopes {
        &self.s().core.scopes
    }
    fn workspaces(&self) -> Option<haruspex_core::workspaces::Workspaces> {
        self.s().core.workspaces.clone()
    }
    fn models(&self) -> &ModelManager {
        &self.s().models
    }
    fn llama(&self) -> &LlamaServer {
        &self.s().llama
    }
    fn llama_host(&self) -> Host {
        Arc::new(self.clone())
    }
    fn image_engine(&self) -> &ImageEngine {
        &self.s().image_engine
    }
    fn engine_host(&self) -> EngineHost {
        self.s().engine_host()
    }
    fn speech_to_text(&self) -> &SpeechToText {
        &self.s().speech_to_text
    }
    fn pocket_tts(&self) -> &PocketTts {
        &self.s().pocket_tts
    }
    fn web(&self) -> &WebHandles {
        &self.s().web
    }
    fn mcp(&self) -> &McpSupervisor {
        &self.s().mcp
    }
    fn mcp_installer(&self) -> &haruspex_services::mcp::McpInstaller {
        &self.s().mcp_installer
    }
    fn mcp_bridge(&self) -> Arc<haruspex_services::mcp::core_bridge::SupervisorMcpBridge> {
        self.s().mcp_bridge.clone()
    }
    fn events(&self) -> haruspex_core::events::EventBus {
        self.s().core.events.clone()
    }
    fn chat_turns(&self) -> &Arc<haruspex_core::chat::ChatTurnService> {
        &self.s().chat
    }
    fn tasks(&self) -> Option<&BackgroundTasks> {
        Some(&self.s().tasks)
    }
    fn media_host(&self) -> MediaHost {
        let s = self.s();
        MediaHost {
            data_dir: Ok(s.folders.data.clone()),
            // Each turn and job names its user's (`MediaHost::for_turn`).
            user_dir: None,
            events: Some(s.events.clone()),
            tasks: Some(s.tasks.clone()),
            video_tasks: Some(s.video_tasks.clone()),
            sidecars: s.sidecars(),
            koko: s.koko.clone(),
            transcriber: s.transcriber(),
            engine: Arc::new(BundledEngine(self.clone())),
        }
    }
    fn progress(&self) -> Arc<dyn Fn(DownloadProgress) + Send + Sync> {
        // A browser follows a download through core's `downloadProgress`
        // events, which the model manager publishes on core's bus itself.
        Arc::new(|_| {})
    }
    fn resource_dir(&self) -> Option<PathBuf> {
        self.s().folders.resources.clone()
    }
    fn data_dir(&self) -> Result<PathBuf, String> {
        Ok(self.s().folders.data.clone())
    }
    fn local_data_dir(&self) -> Result<PathBuf, String> {
        Ok(self.s().folders.data.clone())
    }
    fn cache_dir(&self) -> Result<PathBuf, String> {
        Ok(self.s().folders.cache.clone())
    }
    fn preview(&self) -> Option<&haruspex_services::preview::PreviewServer> {
        Some(&self.s().preview)
    }
    fn pr(&self) -> Option<haruspex_services::code::github_pr::watch::PrHost> {
        Some(crate::tools::pr_host(self.s()))
    }
    fn code_bg(&self) -> &haruspex_services::command_run::background::CodeBgManager {
        &self.s().code_bg
    }
}

impl LlamaHost for ServerHost {
    fn sidecars(&self) -> SidecarHost {
        self.s().sidecars()
    }
    fn crash_log_dir(&self) -> Option<PathBuf> {
        Some(self.s().folders.data.join("logs"))
    }
    fn emit(&self, _event: &str, _payload: Value) {}
    fn find_mmproj(&self, model: &Path) -> Option<PathBuf> {
        self.s().models.find_mmproj_for_model(model)
    }
    fn find_mtp_draft(&self, model: &Path) -> Option<PathBuf> {
        self.s().models.find_mtp_draft_for_model(model)
    }
    fn active_model_path(&self, preferred: Option<&str>) -> Option<String> {
        self.s().models.active_model_path(preferred)
    }
    /// No page talks to llama-server: the browser client goes through the
    /// owner API. So CORS lets no page read its replies.
    fn page_origin(&self) -> Option<String> {
        Some(haruspex_services::server::NO_PAGE_ORIGIN.to_string())
    }
    fn page_open(&self) -> bool {
        false
    }
    fn db(&self) -> Option<InstanceDb> {
        Some(self.s().db.clone())
    }
}

/// The bundled image engine, run by the server.
pub struct BundledEngine(pub ServerHost);

#[async_trait::async_trait]
impl LocalEngine for BundledEngine {
    async fn start(&self, model_id: &str) -> Result<(), ImageEngineError> {
        let s = self.0.s();
        s.image_engine
            .start(&s.engine_host(), s.models.models_dir(), model_id)
            .await
    }

    async fn request(&self, path: &str, body: String, timeout_ms: u64) -> Result<String, String> {
        haruspex_services::image_engine::request(path.to_string(), body, timeout_ms).await
    }

    fn can_edit(&self, model_id: &str) -> bool {
        haruspex_services::image_models::catalogue_with_state(self.0.s().models.models_dir())
            .iter()
            .any(|m| m.id == model_id && m.can_edit)
    }

    fn can_upscale(&self) -> bool {
        haruspex_services::image_models::upscaler_path(self.0.s().models.models_dir()).is_file()
    }

    async fn upscale(&self, png: &[u8], timeout_ms: u64) -> Result<String, String> {
        let s = self.0.s();
        haruspex_services::image_engine::upscale_picture(
            &s.engine_host(),
            s.models.models_dir(),
            png,
            timeout_ms,
        )
        .await
    }
}

/// The owner routes' engine is the desktop window's: a server has none, so
/// every operation says so. Browsers use core's API instead.
struct NoWindow;

impl Dispatch for NoWindow {
    fn op(&self, _op: Value) -> BoxFuture<Result<Value, String>> {
        Box::pin(async { Err("This Haruspex runs with no window.".to_string()) })
    }

    fn subscribe(&self) -> broadcast::Receiver<Value> {
        broadcast::channel(1).1
    }

    fn has_window(&self) -> bool {
        false
    }
}

impl OwnerHost for ServerHost {
    fn auth(&self) -> &AuthConfig {
        &self.s().auth
    }

    fn media(&self) -> Result<DataMedia, String> {
        let s = self.s();
        Ok(DataMedia::new(
            s.core.scopes.clone(),
            s.folders.cache.clone(),
        ))
    }

    fn core_api(&self, media: Arc<DataMedia>) -> HttpApiState {
        let s = self.s();
        let mut state = HttpApiState::new(
            s.core.clone(),
            s.chat.clone(),
            s.jobs.clone(),
            s.auth.clone(),
        )
        .with_code(s.code.clone())
        .with_shell(s.shell.clone())
        .with_shell_pty(Arc::new(s.shell_pty()))
        .with_media(media.clone())
        .with_uploads(media)
        .with_host_rpc(Arc::new(crate::admin::ServerHostRpc {
            services: EnvHostRpc(Arc::new(self.clone())),
            host: self.clone(),
            settings: crate::settings_rpc::SettingsRpc {
                db: s.db.clone(),
                scopes: s.core.scopes.clone(),
                data: s.folders.data.clone(),
                cameras: s.cameras.clone(),
                home: haruspex_services::env_util::home_dir(),
                workspaces: s.core.workspaces.clone(),
            },
        }))
        .with_speech(Arc::new(haruspex_services::owner::speech::KokoSpeech {
            koko: s.koko.clone(),
            host: s.sidecars(),
            data_dir: Some(s.folders.data.clone()),
        }))
        .with_voice(Arc::new(EngineVoice::new(Arc::new(self.clone()))));
        if let Some(web) = &s.folders.web {
            state = state.with_spa_dir(web.clone());
        }
        state
    }

    fn dispatch(&self) -> Arc<dyn Dispatch> {
        Arc::new(NoWindow)
    }

    fn set_engine(&self, _on: bool) {}

    fn users(&self) -> Option<Arc<haruspex_services::owner::users::Users>> {
        Some(Arc::new(haruspex_services::owner::users::Users::new(
            self.s().db.clone(),
        )))
    }

    fn tasks(&self) -> Option<BackgroundTasks> {
        Some(self.s().tasks.clone())
    }
}
