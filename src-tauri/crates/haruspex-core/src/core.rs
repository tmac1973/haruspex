//! Top-level Tauri-free [`HaruspexCore`] facade owning all core services,
//! tool registry, inference client/queue, event bus, secret store/redactor,
//! and pluggable desktop delegate slots.

use futures_util::FutureExt;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use tokio_util::sync::CancellationToken;

use crate::agent::{
    run_agent_loop, run_ephemeral_turn, AgentRuntime, AgentTurnConfig, AgentTurnResult,
    ChatMessage, TokenCalibrationMap,
};
use crate::db::InstanceDb;
use crate::events::EventBus;
use crate::inference::{InferenceClient, InferenceError};
use crate::inference_queue::InferenceQueue;
use crate::keep_awake::{KeepAwakeGuard, NoopKeepAwakeGuard};
use crate::models::ModelManager;
use crate::secrets::{MemorySecretStore, SecretRedactor, SecretStore};
use crate::tools::native::default_tool_registry_full;
use crate::tools::native::email::{EmailService, NoopEmailService};
use crate::tools::native::python::{
    PythonSandboxConfig, PythonSandboxRunner, UvPythonSandboxRunner,
};
use crate::tools::native::web::{NoopWebResearchService, WebResearchService};
use crate::tools::{
    ExternalToolDelegate, InteractionDelegate, NoopScreenCaptureService, ScreenCaptureService,
    ToolRegistry,
};

/// Makes a host for one user, so what a job makes lands in its owner's
/// tables (#1782).
pub type HostFor<T> = Arc<dyn Fn(&crate::scope::UserScope) -> Arc<T> + Send + Sync>;

/// A [`HostFor`] that hands every user `host`: for tests, and a host that
/// keeps nothing of a user's.
pub fn same_for_all<T: ?Sized + Send + Sync + 'static>(host: Arc<T>) -> HostFor<T> {
    Arc::new(move |_: &crate::scope::UserScope| host.clone())
}

/// Configuration passed when constructing [`HaruspexCore`].
pub struct HaruspexCoreConfig {
    pub db: Arc<InstanceDb>,
    pub models_dir: PathBuf,
    pub events: EventBus,
    pub queue: Arc<InferenceQueue>,
    pub secrets: Arc<dyn SecretStore>,
    pub redactor: SecretRedactor,
    pub screen: Arc<dyn ScreenCaptureService>,
    pub keep_awake: Arc<dyn KeepAwakeGuard>,
    pub python: Option<Arc<dyn PythonSandboxRunner>>,
    pub web_research: Option<Arc<dyn WebResearchService>>,
    pub email: Option<Arc<dyn EmailService>>,
    pub tools: Option<ToolRegistry>,
    /// Where each user's data is: the data folder's, or their own.
    pub user_files: crate::scope::UserFilesMode,
}

impl HaruspexCoreConfig {
    /// Minimal headless configuration for unit/integration tests and daemons.
    pub fn headless(db: Arc<InstanceDb>, models_dir: PathBuf) -> Self {
        Self {
            db,
            models_dir,
            events: EventBus::default(),
            queue: Arc::new(InferenceQueue::new()),
            secrets: Arc::new(MemorySecretStore::default()),
            redactor: SecretRedactor::new(),
            screen: Arc::new(NoopScreenCaptureService),
            keep_awake: Arc::new(NoopKeepAwakeGuard),
            python: None,
            web_research: None,
            email: None,
            tools: None,
            user_files: crate::scope::UserFilesMode::Shared,
        }
    }
}

/// Top-level facade mounted as `Arc<HaruspexCore>` in Tauri managed state (desktop)
/// or owned directly by headless daemons / tests.
pub struct HaruspexCore {
    pub data_dir: PathBuf,
    /// The instance's own tables. A user's are reached through `scopes`.
    pub db: Arc<InstanceDb>,
    /// Each user's tables, folders and events (`scope`).
    pub scopes: crate::scope::UserScopes,
    /// The folders each server user may work in; `None` on the desktop and
    /// a server with no users, where nobody is held to any.
    pub workspaces: Option<crate::workspaces::Workspaces>,
    /// Where a folder picker opens on a server with no users, when it is
    /// there (`with_work_folder`).
    work_folder: Option<PathBuf>,
    pub models: ModelManager,
    pub events: EventBus,
    pub queue: Arc<InferenceQueue>,
    pub inference: InferenceClient,
    pub tools: Arc<ToolRegistry>,
    pub secrets: Arc<dyn SecretStore>,
    pub redactor: SecretRedactor,
    pub screen: Arc<dyn ScreenCaptureService>,
    pub keep_awake: Arc<dyn KeepAwakeGuard>,
    pub python: Arc<dyn PythonSandboxRunner>,
    pub email: Arc<dyn EmailService>,
    /// The host's web search and fetch, for a pipeline that reads the web
    /// itself (a news feed) rather than through a model's tool call.
    pub web_research: Arc<dyn WebResearchService>,
    pub calibrations: TokenCalibrationMap,
    desktop_external: Arc<RwLock<Option<Arc<dyn ExternalToolDelegate>>>>,
    desktop_interaction: Arc<RwLock<Option<Arc<dyn InteractionDelegate>>>>,
    code_write_host: Arc<RwLock<Arc<dyn crate::code_writes::CodeWriteHost>>>,
    job_worktrees: Arc<RwLock<Option<Arc<dyn crate::job_worktree::JobWorktreeHost>>>>,
    subtask_worktrees: Arc<RwLock<Option<Arc<dyn crate::subtask_worktree::SubtaskWorktreeHost>>>>,
    notifier: Arc<RwLock<Option<Arc<dyn crate::notify::Notifier>>>>,
    job_backup: Arc<RwLock<Option<Arc<dyn crate::job_backup::JobBackupHost>>>>,
    job_images: Arc<RwLock<Option<HostFor<dyn crate::job_images::JobImageHost>>>>,
    job_video: Arc<RwLock<Option<HostFor<dyn crate::job_video::JobVideoHost>>>>,
    job_model3d: Arc<RwLock<Option<Arc<dyn crate::job_model3d::JobModel3dHost>>>>,
    job_sound: Arc<RwLock<Option<HostFor<dyn crate::job_media::JobSoundHost>>>>,
    job_media: Arc<RwLock<Option<HostFor<dyn crate::job_media::JobMediaHost>>>>,
    model_judges: Arc<RwLock<Option<Arc<dyn crate::model_judge::ModelJudgeHost>>>>,
}

impl HaruspexCore {
    /// The folders `user_id` may work in; `None` when they are held to none
    /// (`workspaces`).
    pub fn roots_for(&self, user_id: Option<&str>) -> Result<Option<Vec<PathBuf>>, String> {
        match (&self.workspaces, user_id) {
            (Some(workspaces), Some(id)) => workspaces.roots_for(&self.db, id),
            _ => Ok(None),
        }
    }

    /// Open folder pickers in `folder` on a server with no users. The home
    /// folder there is the data folder when it runs as a service or in a
    /// container.
    pub fn with_work_folder(mut self, folder: impl Into<PathBuf>) -> Self {
        self.work_folder = Some(folder.into());
        self
    }

    /// Where `user_id`'s folder picker opens, when it is there: their own
    /// folder on a server with users (`workspaces`), the work folder on one
    /// with none.
    pub fn own_folder(&self, user_id: Option<&str>) -> Result<Option<PathBuf>, String> {
        match (&self.workspaces, user_id) {
            (Some(workspaces), Some(id)) => workspaces.own_folder(&self.db, id),
            (Some(_), None) => Ok(None),
            (None, _) => Ok(self.work_folder.clone().filter(|p| p.is_dir())),
        }
    }

    /// Whether Settings → Remote control → Allow remote shell access is on.
    pub fn remote_shell_allowed(&self) -> bool {
        crate::settings::get_section_value(&self.db, crate::settings::SettingsSection::Remote)
            .ok()
            .flatten()
            .and_then(|v| {
                v.get("ownerApiAllowShell")
                    .and_then(serde_json::Value::as_bool)
            })
            .unwrap_or(false)
    }

    /// Where `user_id`'s commands run when nothing else decides it (their
    /// jobs, whatever started them). The desktop, a server with no users and
    /// an admin: as the app's own account. Anyone else with a shell (Settings
    /// → Users → Shell), while remote shell access is on: in the command
    /// sandbox, held to their folders. Everyone else: nowhere.
    pub fn command_reach_for(&self, user_id: Option<&str>) -> crate::tools::reach::CommandReach {
        use crate::tools::reach::CommandReach;
        let Some(id) = user_id else {
            return CommandReach::Own;
        };
        let user = match self.db.get_user(id) {
            Ok(Some(user)) => user,
            _ => return CommandReach::Denied,
        };
        if user.admin {
            return CommandReach::Own;
        }
        if user.shell == crate::db::ShellAccess::Off || !self.remote_shell_allowed() {
            return CommandReach::Denied;
        }
        match self.roots_for(Some(id)) {
            Ok(Some(folders)) if !folders.is_empty() => {
                CommandReach::Confined(std::sync::Arc::new(folders))
            }
            _ => CommandReach::Denied,
        }
    }

    /// `raw` as a working folder for `user_id`: one a remote client may name
    /// (`validate_remote_workdir`), inside their folders when they are held
    /// to some. Canonical.
    pub fn folder_for(&self, user_id: Option<&str>, raw: &str) -> Result<PathBuf, String> {
        let roots = self.roots_for(user_id)?;
        crate::workspaces::check_folder(raw, &self.data_dir, roots.as_deref())
    }

    /// `raw` as the folder `user_id` makes a new project called `name` in:
    /// as [`Self::folder_for`], and the home folder too.
    pub fn parent_for(
        &self,
        user_id: Option<&str>,
        raw: &str,
        name: &str,
    ) -> Result<PathBuf, String> {
        let roots = self.roots_for(user_id)?;
        crate::workspaces::check_parent(raw, name, &self.data_dir, roots.as_deref())
    }

    pub fn new(cfg: HaruspexCoreConfig) -> Self {
        let python_data_dir = cfg
            .models_dir
            .parent()
            .unwrap_or(&cfg.models_dir)
            .to_path_buf();
        let python: Arc<dyn PythonSandboxRunner> = cfg.python.unwrap_or_else(|| {
            Arc::new(UvPythonSandboxRunner::new(PythonSandboxConfig::in_dir(
                &python_data_dir,
            )))
        });
        let web_research: Arc<dyn WebResearchService> = cfg
            .web_research
            .unwrap_or_else(|| Arc::new(NoopWebResearchService));
        let email: Arc<dyn EmailService> = cfg.email.unwrap_or_else(|| Arc::new(NoopEmailService));
        let models = ModelManager::new(cfg.models_dir, cfg.events.clone());
        let inference = InferenceClient::new(cfg.redactor.clone());
        let tools = Arc::new(cfg.tools.unwrap_or_else(|| {
            default_tool_registry_full(
                python.clone(),
                web_research.clone(),
                email.clone(),
                python_data_dir.clone(),
            )
        }));
        let (scopes, workspaces) = match cfg.user_files {
            crate::scope::UserFilesMode::Shared => (
                crate::scope::UserScopes::new(
                    cfg.db.clone(),
                    cfg.events.clone(),
                    python_data_dir.clone(),
                ),
                None,
            ),
            crate::scope::UserFilesMode::PerUser {
                prepare,
                workspaces,
            } => (
                crate::scope::UserScopes::with_user_files(
                    cfg.db.clone(),
                    cfg.events.clone(),
                    python_data_dir.clone(),
                    prepare,
                ),
                workspaces.map(crate::workspaces::Workspaces::new),
            ),
        };
        Self {
            data_dir: python_data_dir,
            db: cfg.db,
            scopes,
            workspaces,
            work_folder: None,
            models,
            events: cfg.events,
            queue: cfg.queue,
            inference,
            tools,
            secrets: cfg.secrets,
            redactor: cfg.redactor,
            screen: cfg.screen,
            keep_awake: cfg.keep_awake,
            python,
            email,
            web_research,
            calibrations: TokenCalibrationMap::new(),
            desktop_external: Arc::new(RwLock::new(None)),
            desktop_interaction: Arc::new(RwLock::new(None)),
            code_write_host: Arc::new(RwLock::new(Arc::new(
                crate::code_writes::LocalCodeWriteHost::default(),
            ))),
            job_worktrees: Arc::new(RwLock::new(None)),
            subtask_worktrees: Arc::new(RwLock::new(None)),
            notifier: Arc::new(RwLock::new(None)),
            job_backup: Arc::new(RwLock::new(None)),
            job_images: Arc::new(RwLock::new(None)),
            job_video: Arc::new(RwLock::new(None)),
            job_model3d: Arc::new(RwLock::new(None)),
            job_sound: Arc::new(RwLock::new(None)),
            job_media: Arc::new(RwLock::new(None)),
            model_judges: Arc::new(RwLock::new(None)),
        }
    }

    /// Execute Python code through the configured host-side sandbox runner.
    pub async fn run_python(
        &self,
        req: crate::tools::native::python::PythonExecutionRequest,
    ) -> Result<crate::tools::native::python::PythonExecutionResult, String> {
        self.python
            .run(req, &self.redactor, CancellationToken::new())
            .await
    }

    /// After chats or Code sessions are deleted (`session_ids`), or at
    /// start-up (none): drop their Python scratch files, and give back the
    /// sandbox's hold on working folders no session names any more.
    pub async fn forget_python_sessions(&self, session_ids: Vec<String>) {
        let users: Vec<_> = self.scopes.all().into_iter().map(|s| s.db).collect();
        let in_use = tokio::task::spawn_blocking(move || python_folders_in_use(&users))
            .await
            .unwrap_or_default();
        self.python.forget_sessions(&session_ids, in_use).await;
    }

    pub fn set_external_delegate(&self, delegate: Option<Arc<dyn ExternalToolDelegate>>) {
        if let Ok(mut guard) = self.desktop_external.write() {
            *guard = delegate;
        }
    }

    /// The host that keeps Code folders' leases and the files saved for
    /// Rewind. One per core, so every turn in it is held to the same leases.
    pub fn set_code_write_host(&self, host: Arc<dyn crate::code_writes::CodeWriteHost>) {
        if let Ok(mut guard) = self.code_write_host.write() {
            *guard = host;
        }
    }

    pub fn code_write_host(&self) -> Arc<dyn crate::code_writes::CodeWriteHost> {
        match self.code_write_host.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// The host's git for job worktrees (a GitHub request's checkout).
    pub fn set_job_worktree_host(&self, host: Arc<dyn crate::job_worktree::JobWorktreeHost>) {
        if let Ok(mut guard) = self.job_worktrees.write() {
            *guard = Some(host);
        }
    }

    pub fn job_worktree_host(&self) -> Option<Arc<dyn crate::job_worktree::JobWorktreeHost>> {
        self.job_worktrees.read().ok().and_then(|g| g.clone())
    }

    /// The host's git for writing subtasks' copies of a session's folder.
    pub fn set_subtask_worktree_host(
        &self,
        host: Arc<dyn crate::subtask_worktree::SubtaskWorktreeHost>,
    ) {
        if let Ok(mut guard) = self.subtask_worktrees.write() {
            *guard = Some(host);
        }
    }

    pub fn subtask_worktree_host(
        &self,
    ) -> Option<Arc<dyn crate::subtask_worktree::SubtaskWorktreeHost>> {
        self.subtask_worktrees.read().ok().and_then(|g| g.clone())
    }

    /// The host's backups, for the backup job.
    pub fn set_job_backup(&self, host: Arc<dyn crate::job_backup::JobBackupHost>) {
        if let Ok(mut guard) = self.job_backup.write() {
            *guard = Some(host);
        }
    }

    /// The host's backups; `None` in a core with no host for them.
    pub fn job_backup(&self) -> Option<Arc<dyn crate::job_backup::JobBackupHost>> {
        self.job_backup.read().ok().and_then(|g| g.clone())
    }

    /// The host's desktop notifications.
    pub fn set_notifier(&self, notifier: Arc<dyn crate::notify::Notifier>) {
        if let Ok(mut guard) = self.notifier.write() {
            *guard = Some(notifier);
        }
    }

    /// Show a desktop notification, when the host can.
    pub fn notify(&self, title: &str, body: &str) {
        let notifier = self.notifier.read().ok().and_then(|g| g.clone());
        if let Some(n) = notifier {
            n.notify(title, body);
        }
    }

    /// The host's image models, for a job that draws, made for each run's owner.
    pub fn set_job_images(&self, make: HostFor<dyn crate::job_images::JobImageHost>) {
        if let Ok(mut guard) = self.job_images.write() {
            *guard = Some(make);
        }
    }

    /// The host's image models; `None` in a core with no host for them. What it makes goes to `user`.
    pub fn job_images(
        &self,
        user: &crate::scope::UserScope,
    ) -> Option<Arc<dyn crate::job_images::JobImageHost>> {
        let make = self.job_images.read().ok().and_then(|g| g.clone())?;
        Some(make(user))
    }

    /// The host's video models, for a job that makes clips, made for each run's owner.
    pub fn set_job_video(&self, make: HostFor<dyn crate::job_video::JobVideoHost>) {
        if let Ok(mut guard) = self.job_video.write() {
            *guard = Some(make);
        }
    }

    /// The host's video models; `None` in a core with no host for them. What it makes goes to `user`.
    pub fn job_video(
        &self,
        user: &crate::scope::UserScope,
    ) -> Option<Arc<dyn crate::job_video::JobVideoHost>> {
        let make = self.job_video.read().ok().and_then(|g| g.clone())?;
        Some(make(user))
    }

    /// Install the host's 3D models, for jobs that make things with them.
    /// They are the same for everyone, and nothing is kept in a user's tables.
    pub fn set_job_model3d(&self, host: Arc<dyn crate::job_model3d::JobModel3dHost>) {
        if let Ok(mut guard) = self.job_model3d.write() {
            *guard = Some(host);
        }
    }

    /// The host's 3D models; `None` without a host.
    pub fn job_model3d(&self) -> Option<Arc<dyn crate::job_model3d::JobModel3dHost>> {
        self.job_model3d.read().ok().and_then(|g| g.clone())
    }

    /// The host's music and speech, for a job with sound, made for each run's owner.
    pub fn set_job_sound(&self, make: HostFor<dyn crate::job_media::JobSoundHost>) {
        if let Ok(mut guard) = self.job_sound.write() {
            *guard = Some(make);
        }
    }

    /// The host's music and speech; `None` in a core with no host for them. What it makes goes to `user`.
    pub fn job_sound(
        &self,
        user: &crate::scope::UserScope,
    ) -> Option<Arc<dyn crate::job_media::JobSoundHost>> {
        let make = self.job_sound.read().ok().and_then(|g| g.clone())?;
        Some(make(user))
    }

    /// The host's video and audio commands, for a job that cuts and renders, made for each run's owner.
    pub fn set_job_media(&self, make: HostFor<dyn crate::job_media::JobMediaHost>) {
        if let Ok(mut guard) = self.job_media.write() {
            *guard = Some(make);
        }
    }

    /// The host's video and audio commands; `None` in a core with no host. What it makes goes to `user`.
    pub fn job_media(
        &self,
        user: &crate::scope::UserScope,
    ) -> Option<Arc<dyn crate::job_media::JobMediaHost>> {
        let make = self.job_media.read().ok().and_then(|g| g.clone())?;
        Some(make(user))
    }

    /// The host's text embedder. Without one, memory is off.
    pub fn set_memory_embedder(&self, embedder: Arc<dyn crate::memory_embedder::MemoryEmbedder>) {
        self.tools.set_memory_embedder(embedder);
    }

    /// The host's Python linter, for the lint a write of a `.py` file gets.
    /// Without one, writes carry no diagnostics.
    pub fn set_python_linter(&self, linter: Arc<dyn crate::python_lint::PythonLinter>) {
        self.tools.set_python_linter(linter);
    }

    /// The embedder, when memory should do anything right now for the
    /// instance's own user ([`Self::active_memory_embedder_for`]).
    pub fn active_memory_embedder(
        &self,
    ) -> Option<Arc<dyn crate::memory_embedder::MemoryEmbedder>> {
        self.active_memory_embedder_for(&self.scopes.local().db)
    }

    /// The embedder, when memory should do anything right now for `user`:
    /// their Settings → Memory is on, the host set an embedder, and its
    /// model is on disk.
    pub fn active_memory_embedder_for(
        &self,
        user: &crate::db::UserDb,
    ) -> Option<Arc<dyn crate::memory_embedder::MemoryEmbedder>> {
        crate::memory_embedder::active_embedder(&self.db, user, &self.tools.memory_embedder_slot())
    }

    /// The host's judge of 3D models, for the models job.
    pub fn set_model_judges(&self, host: Arc<dyn crate::model_judge::ModelJudgeHost>) {
        if let Ok(mut guard) = self.model_judges.write() {
            *guard = Some(host);
        }
    }

    /// A judge of the 3D models under `workdir`, stopped by `cancel`; `None`
    /// in a core with no host for it, or a host that can't judge.
    pub fn model_judge(
        &self,
        workdir: &std::path::Path,
        cancel: CancellationToken,
    ) -> Option<Arc<dyn crate::model_judge::ModelJudge>> {
        let host = self.model_judges.read().ok().and_then(|g| g.clone())?;
        host.model_judge(workdir, cancel)
    }

    pub fn external_delegate(&self) -> Option<Arc<dyn ExternalToolDelegate>> {
        self.desktop_external.read().ok().and_then(|g| g.clone())
    }

    pub fn set_desktop_interaction_delegate(&self, delegate: Option<Arc<dyn InteractionDelegate>>) {
        if let Ok(mut guard) = self.desktop_interaction.write() {
            *guard = delegate;
        }
    }

    pub fn desktop_interaction_delegate(&self) -> Option<Arc<dyn InteractionDelegate>> {
        self.desktop_interaction.read().ok().and_then(|g| g.clone())
    }

    /// The agent's runtime for the instance's own user.
    pub fn agent_runtime(&self) -> AgentRuntime<'_> {
        AgentRuntime {
            user_db: Some(self.scopes.local().db),
            user_paths: Some(self.scopes.local().paths),
            ..self.agent_runtime_on(&self.events)
        }
    }

    /// The agent's runtime for `scope`'s turn: its events carry the user,
    /// and its tools reach their data.
    fn agent_runtime_for<'a>(&'a self, scope: &'a crate::scope::UserScope) -> AgentRuntime<'a> {
        AgentRuntime {
            user_db: Some(scope.db.clone()),
            user_paths: Some(scope.paths.clone()),
            ..self.agent_runtime_on(&scope.events)
        }
    }

    fn agent_runtime_on<'a>(&'a self, bus: &'a crate::events::EventBus) -> AgentRuntime<'a> {
        AgentRuntime {
            client: &self.inference,
            queue: &self.queue,
            bus,
            redactor: &self.redactor,
            registry: &self.tools,
            calibrations: &self.calibrations,
            screen: self.screen.clone(),
            db: Some(self.db.clone()),
            user_db: None,
            user_paths: None,
        }
    }

    /// Run a full multi-round agent turn with an explicit per-turn `InteractionDelegate`.
    pub async fn run_agent_turn(
        &self,
        config: AgentTurnConfig,
        messages: Vec<ChatMessage>,
        interaction: Arc<dyn InteractionDelegate>,
        external_override: Option<Arc<dyn ExternalToolDelegate>>,
        cancel: CancellationToken,
    ) -> Result<AgentTurnResult, InferenceError> {
        let external = external_override.or_else(|| self.external_delegate());
        let scope = config.scope.clone().unwrap_or_else(|| self.scopes.local());
        let runtime = self.agent_runtime_for(&scope);
        let config = self.without_switched_off_tools(config);
        let (session_id, turn_id) = (config.session_id.clone(), config.turn_id.clone());
        // A panic in a tool must still end the turn with an error: else a
        // Code, chat or shell turn's task dies before it frees its session,
        // the window never hears the turn end, and its Stop reaches nothing.
        let turn = run_agent_loop(config, messages, &runtime, interaction, external, cancel);
        match std::panic::AssertUnwindSafe(turn).catch_unwind().await {
            Ok(result) => result,
            Err(panic) => {
                let what = panic_text(panic.as_ref());
                log::error!("[agent] turn {turn_id} of {session_id} panicked: {what}");
                let message = self.redactor.redact(&format!(
                    "Haruspex hit an internal error, so the turn stopped ({what}). Send \"continue\" to carry on."
                ));
                // The loop's own end event never went out.
                runtime.bus.publish(crate::events::CoreEvent::TurnError {
                    session_id,
                    turn_id,
                    message: message.clone(),
                    cancelled: false,
                });
                Err(InferenceError::Internal { message })
            }
        }
    }

    /// `config`, told which of the registry's tools the user has switched
    /// off in Settings.
    fn without_switched_off_tools(&self, mut config: AgentTurnConfig) -> AgentTurnConfig {
        use crate::tools::settings_gates::{
            code_helpers_switched_off, families_switched_off, tools_without_a_backend,
        };
        let user = config
            .scope
            .as_ref()
            .map_or_else(|| self.scopes.local().db, |s| s.db.clone());
        let mut off = self
            .tools
            .names_in_families(&families_switched_off(&self.db, Some(&user)));
        off.extend(
            tools_without_a_backend(&self.db)
                .into_iter()
                .map(String::from),
        );
        // A job's turn names the helpers it uses, and gets them whatever the
        // switch says; any other turn gets a helper only while it is on.
        // The Shell has no helpers: the switches of the two tools it shares
        // with Code are Code's.
        let shell = config.profile == crate::tools::ToolModeProfile::Shell;
        let named = |name: &str| {
            (shell && matches!(name, "draw_texture" | "make_asset"))
                || config
                    .tool_allowlist
                    .as_ref()
                    .is_some_and(|allow| allow.contains(name))
                || config
                    .override_tools
                    .as_ref()
                    .is_some_and(|defs| defs.iter().any(|d| d.function.name == name))
        };
        // A Code session that chose its own helpers has those.
        let chosen = (config.profile == crate::tools::ToolModeProfile::Code)
            .then(|| crate::tools::settings_gates::session_helpers(&user, &config.session_id))
            .flatten();
        off.extend(
            code_helpers_switched_off(&self.db, Some(&user), chosen.as_deref(), named)
                .into_iter()
                .map(String::from),
        );
        // `remember_this` is offered only while memory works, as in the
        // window (`memoryWritable`).
        if self.active_memory_embedder_for(&user).is_none() {
            off.insert("remember_this".to_string());
        }
        config.switched_off_tools = off;
        config
    }

    /// Run an ephemeral single-turn evaluation with an explicit per-turn `InteractionDelegate`.
    pub async fn run_ephemeral(
        &self,
        config: AgentTurnConfig,
        system_prompt: impl Into<String>,
        user_prompt: impl Into<String>,
        interaction: Arc<dyn InteractionDelegate>,
        external_override: Option<Arc<dyn ExternalToolDelegate>>,
        cancel: CancellationToken,
    ) -> Result<AgentTurnResult, InferenceError> {
        let external = external_override.or_else(|| self.external_delegate());
        let scope = config.scope.clone().unwrap_or_else(|| self.scopes.local());
        let runtime = self.agent_runtime_for(&scope);
        let config = self.without_switched_off_tools(config);
        run_ephemeral_turn(
            config,
            system_prompt,
            user_prompt,
            &runtime,
            interaction,
            external,
            cancel,
        )
        .await
    }
}

/// The working folders that chats and Code sessions still name, which keep
/// their Python sandbox grants. A WSL session's root is a Linux path that
/// Windows Python never runs in.
fn python_folders_in_use(users: &[crate::db::UserDb]) -> Vec<std::path::PathBuf> {
    let code = users
        .iter()
        .flat_map(|u| u.list_code_sessions().unwrap_or_default())
        .filter(|s| s.wsl_distro.is_none())
        .map(|s| s.root);
    let chats = users
        .iter()
        .flat_map(|u| u.list_conversations().unwrap_or_default())
        .filter_map(|c| c.working_dir);
    code.chain(chats)
        .filter(|p| !p.trim().is_empty())
        .map(std::path::PathBuf::from)
        .collect()
}

/// What a panic said, for the turn's or the job run's error and the log.
pub(crate) fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic with no message".into())
}
