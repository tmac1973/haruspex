//! Unified tool trait, registry, tier/deferred policy, and execution dispatch.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::db::InstanceDb;
use crate::events::EventBus;
use crate::inference::ModelCapabilityTier;
use crate::secrets::SecretRedactor;
use crate::tools::delegates::{
    ExternalToolDelegate, InteractionDelegate, ScreenCaptureService, ToolOutput,
};
use crate::tools::deploy::DeployHost;

/// OpenAI-compatible tool schema sent in `chat/completions` requests.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolDefinition {
    #[serde(rename = "type")]
    pub kind: String,
    pub function: ToolFunctionDef,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolFunctionDef {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

impl ToolDefinition {
    pub fn function(
        name: impl Into<String>,
        description: impl Into<String>,
        parameters: Value,
    ) -> Self {
        Self {
            kind: "function".to_string(),
            function: ToolFunctionDef {
                name: name.into(),
                description: description.into(),
                parameters,
            },
        }
    }
}

/// Execution context passed to every [`NativeTool::execute`] invocation.
#[derive(Clone)]
pub struct ToolExecContext {
    pub session_id: String,
    pub turn_id: String,
    /// The kind of turn this call belongs to.
    pub profile: ToolModeProfile,
    /// The Shell tab terminal this turn drives, when it drives one.
    pub pty_session: Option<u32>,
    /// The turn is deep research: a search asks for more results.
    pub deep_research: bool,
    /// The turn only reads: it has no file-writing tools, and every command
    /// it runs is checked with the user first.
    pub read_only: bool,
    pub workdir: Option<PathBuf>,
    pub db: Option<Arc<InstanceDb>>,
    /// The turn's user's tables (`scope::UserScope::db`).
    pub user_db: Option<crate::db::UserDb>,
    /// The turn's user's folders: their notebook files, skills, voices and
    /// caches.
    pub user_paths: Option<crate::scope::UserPaths>,
    pub bus: EventBus,
    pub redactor: SecretRedactor,
    pub screen: Arc<dyn ScreenCaptureService>,
    pub interaction: Arc<dyn InteractionDelegate>,
    pub external: Option<Arc<dyn ExternalToolDelegate>>,
    pub cancel: CancellationToken,
    /// The pictures the user attached to the message this turn answers, as
    /// the message carries them (data URLs): what an image tool's
    /// "attached" names (`ToolContext.userImages`).
    pub user_images: Vec<String>,
    /// The audio-cache hashes of the files attached to the newest user
    /// message that has any: what a music tool's "attached" names
    /// (`ToolContext.userAudio`).
    pub user_audio: Vec<String>,
    /// The model the turn runs on, for a tool that starts a sub-agent on the
    /// same one (`delegate`). None outside a model turn.
    pub descriptor: Option<crate::inference::BackendDescriptor>,
    /// The turn's skills (`AgentTurnConfig::skills`).
    pub skills: Option<Arc<super::turn_skills::TurnSkills>>,
}

impl ToolExecContext {
    /// The server user whose turn this is, if any: the one its events carry.
    pub fn user_id(&self) -> Option<&str> {
        self.bus.user()
    }
}

/// Metadata controlling how a tool is exposed across capability tiers and modes.
#[derive(Clone, Debug)]
pub struct ToolMeta {
    pub name: String,
    pub family: String,
    /// If true, this tool is hidden behind `load_tools` / `use_tool` on small-lean tiers.
    pub deferred_on_lean: bool,
    /// True for read-only tools safe to execute in parallel batches.
    pub parallel_safe: bool,
}

/// Native Rust tool executed directly inside `haruspex-core`.
#[async_trait]
pub trait NativeTool: Send + Sync {
    fn definition(&self) -> ToolDefinition;
    fn meta(&self) -> ToolMeta;
    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput;
}

pub use super::mcp::{McpToolBridge, MCP_TOOL_PREFIX};

/// Host-supplied bridge for executing a shell command inside a live interactive PTY
/// so the user watches the command and its output in real time inside the Shell terminal.
#[async_trait]
pub trait ShellPtyExecutor: Send + Sync {
    /// Run `command` at the terminal's prompt and wait up to `timeout` for
    /// it to finish. A command still running then keeps the terminal; what
    /// comes back says so.
    async fn run_in_pty(
        &self,
        pty_session_id: u32,
        command: &str,
        timeout: std::time::Duration,
        cancel: CancellationToken,
    ) -> Result<String, String>;
}

/// A background command a host started (`run_command` with `background` or
/// `watch`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackgroundStarted {
    /// What `command_output` and `command_stop` take.
    pub id: String,
    /// How to name its process to the model ("PID 4242"); None when nothing
    /// the model could use (a WSL relay's pid).
    pub process: Option<String>,
    /// A `watch` will be reported: a window is there to send the turn.
    pub watched: bool,
}

/// How one `run_command` ended.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandOutcome {
    pub stdout: String,
    pub stderr: String,
    /// `None` when a signal ended the process.
    pub exit_code: Option<i32>,
    /// The timeout or a cancel ended it.
    pub killed: bool,
    pub duration_ms: u32,
    /// The kernel ended it for going over its memory limit.
    pub out_of_memory: bool,
    /// It finished, but something it left running in the background
    /// (`server &`) kept its output open, so that was stopped.
    pub stopped_background: bool,
}

/// How a command is confined (the host's `command_sandbox`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandSandbox {
    /// No network but localhost, a scrubbed environment, no local sockets
    /// or credential files.
    NoNetwork,
}

/// Whether [`CommandSandbox::NoNetwork`] works on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxProbe {
    pub available: bool,
    /// Why not, in a sentence; `None` when it is available.
    pub reason: Option<String>,
}

/// What `run_command` needs from the computer it runs on, outside a terminal.
#[async_trait]
pub trait CommandHost: Send + Sync {
    /// The app's own folders and local services, which a project's commands
    /// leave alone (see `tools::native::boundary`).
    fn protected_targets(&self) -> crate::tools::native::boundary::ProtectedTargets;

    /// Run `command` in a fresh shell in `cwd` until it ends, `timeout_secs`
    /// pass, or `cancel` fires. Every process it started stops with it.
    async fn run(
        &self,
        command: &str,
        cwd: &std::path::Path,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> Result<CommandOutcome, String>;

    /// Whether this host can run a command in [`CommandSandbox::NoNetwork`].
    async fn sandbox_probe(&self) -> SandboxProbe {
        SandboxProbe {
            available: false,
            reason: Some("this host has no command sandbox".into()),
        }
    }

    /// The PowerShell a command in `cwd` runs in, when it runs in one (a
    /// folder on Windows); None for bash, a WSL distro, or a host that can't
    /// tell. What the Code prompt tells the model to write for.
    fn powershell(&self, _cwd: &std::path::Path) -> Option<crate::prompts::powershell::PowerShell> {
        None
    }

    /// Start `command` in `cwd` and return at once, the process owned by the
    /// Code session `owner` (it stops when that session does). With `watch`,
    /// the session is sent a turn when it ends, where a window can send one.
    async fn start_background(
        &self,
        _command: &str,
        _cwd: &std::path::Path,
        _owner: &str,
        _watch: bool,
    ) -> Result<BackgroundStarted, String> {
        Err("this host can't run background commands".into())
    }

    /// Stop the background commands `ids` ([`BackgroundStarted::id`]) and
    /// everything they started. One already stopped is passed over.
    async fn stop_background(&self, _ids: &[String]) {}

    /// [`Self::run`], in the command sandbox, writing only in `folders`
    /// (a server user's, `CommandReach::Confined`), with the network when
    /// `network`. A host that can't confine refuses; it never runs such a
    /// command unconfined.
    async fn run_confined(
        &self,
        _command: &str,
        _cwd: &std::path::Path,
        _folders: &[std::path::PathBuf],
        _network: bool,
        _timeout_secs: u64,
        _cancel: CancellationToken,
    ) -> Result<CommandOutcome, String> {
        Err("this computer can't hold a command to your folders".into())
    }

    /// [`Self::start_background`], confined as [`Self::run_confined`].
    async fn start_background_confined(
        &self,
        _command: &str,
        _cwd: &std::path::Path,
        _owner: &str,
        _watch: bool,
        _folders: &[std::path::PathBuf],
    ) -> Result<BackgroundStarted, String> {
        Err("this computer can't hold a command to your folders".into())
    }

    /// [`Self::run`], inside `sandbox` when one is given. A host with no
    /// sandbox refuses such a command; it never runs it unconfined.
    async fn run_sandboxed(
        &self,
        command: &str,
        cwd: &std::path::Path,
        timeout_secs: u64,
        sandbox: Option<CommandSandbox>,
        cancel: CancellationToken,
    ) -> Result<CommandOutcome, String> {
        match sandbox {
            None => self.run(command, cwd, timeout_secs, cancel).await,
            Some(_) => Err("this host has no command sandbox".into()),
        }
    }
}

/// Host-supplied bridge exposing Rust-owned host tools (PDFium/DOCX/XLSX,
/// CalDAV/CardDAV, camera, video/whisper/voices, interactive shell/background
/// commands/tasks, 3D/delegate) headlessly to `haruspex-core` without coupling
/// `haruspex-core` to Tauri.
#[async_trait]
pub trait HostToolBridge: Send + Sync {
    fn definitions(&self) -> Vec<(ToolDefinition, ToolMeta)>;
    async fn execute(&self, name: &str, args: Value, ctx: &ToolExecContext) -> Option<ToolOutput>;
}

/// Mode profile controlling which tool families are offered on a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolModeProfile {
    Chat,
    Code,
    Shell,
    Job,
    Guest,
}

/// Policy inputs for selecting the active vs. deferred tool set for a turn.
#[derive(Clone, Debug)]
pub struct ToolPolicy {
    pub tier: ModelCapabilityTier,
    pub profile: ToolModeProfile,
    /// Optional explicit allowlist of tool names (overrides profile defaults when `Some`).
    pub allowlist: Option<HashSet<String>>,
    /// Families already loaded via `load_tools` in this turn.
    pub loaded_families: HashSet<String>,
    /// True when an `ExternalToolDelegate` is connected (enables `run_python`, etc.).
    pub external_available: bool,
    /// Whether deferred families are held back until loaded. `None`: the
    /// small-lean tier defers (lean mode, a small or unknown local model).
    pub defer: Option<bool>,
}

/// The families Settings → General → Load tools when needed holds back on a
/// turn that isn't on the small-lean tier: the groups the `tool-loading`
/// guide page names. The small-lean tier holds back every `deferred_on_lean`
/// family. A Chat turn in lean mode holds none back: it has a list of its own
/// (`tools::lean`).
pub const ON_DEMAND_FAMILIES: &[&str] = &[
    "documents",
    "files",
    "email",
    "calendar",
    "contacts",
    "screen",
    "camera",
    "video",
];

impl ToolPolicy {
    /// Whether this turn holds deferred families back until loaded.
    pub fn defers(&self) -> bool {
        self.defer
            .unwrap_or(self.tier == ModelCapabilityTier::SmallLean)
    }

    /// Whether this turn holds `family` (a `deferred_on_lean` one) back
    /// until the model loads it.
    pub fn holds_back(&self, family: &str) -> bool {
        self.defers()
            && (self.tier == ModelCapabilityTier::SmallLean || ON_DEMAND_FAMILIES.contains(&family))
    }
}

impl Default for ToolPolicy {
    fn default() -> Self {
        Self {
            tier: ModelCapabilityTier::Medium,
            profile: ToolModeProfile::Chat,
            allowlist: None,
            loaded_families: HashSet::new(),
            external_available: false,
            defer: None,
        }
    }
}

/// Central registry of native Rust tools, external tool schemas, and optional MCP/PTY/host bridges.
#[derive(Default)]
pub struct ToolRegistry {
    native: BTreeMap<String, Arc<dyn NativeTool>>,
    external_schemas: BTreeMap<String, (ToolDefinition, ToolMeta)>,
    mcp: std::sync::RwLock<Option<Arc<dyn McpToolBridge>>>,
    shell_pty: std::sync::RwLock<Option<Arc<dyn ShellPtyExecutor>>>,
    command_host: std::sync::RwLock<Option<Arc<dyn CommandHost>>>,
    /// The app a project deploys to, and what to ask before changing it.
    deploy: std::sync::RwLock<Option<Arc<dyn DeployHost>>>,
    host_tools: std::sync::RwLock<Option<Arc<dyn HostToolBridge>>>,
    /// The host's text embedder, shared with `remember_this`.
    memory_embedder: crate::memory_embedder::MemoryEmbedderSlot,
    /// The host's Python linter, shared with the file-writing tools.
    python_linter: crate::python_lint::PythonLinterSlot,
    /// The last `check_3d` of each file, for the next one's diff.
    check3d_history: super::check3d_history::Check3dHistory,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Where the host's text embedder goes, for a tool that stores memories.
    pub fn memory_embedder_slot(&self) -> crate::memory_embedder::MemoryEmbedderSlot {
        self.memory_embedder.clone()
    }

    pub fn set_memory_embedder(&self, embedder: Arc<dyn crate::memory_embedder::MemoryEmbedder>) {
        if let Ok(mut guard) = self.memory_embedder.write() {
            *guard = Some(embedder);
        }
    }

    /// Where the host's Python linter goes, for a tool that writes files.
    pub fn python_linter_slot(&self) -> crate::python_lint::PythonLinterSlot {
        self.python_linter.clone()
    }

    pub fn set_python_linter(&self, linter: Arc<dyn crate::python_lint::PythonLinter>) {
        if let Ok(mut guard) = self.python_linter.write() {
            *guard = Some(linter);
        }
    }

    pub fn set_host_bridge(&self, bridge: Arc<dyn HostToolBridge>) {
        if let Ok(mut guard) = self.host_tools.write() {
            *guard = Some(bridge);
        }
    }

    fn host_bridge(&self) -> Option<Arc<dyn HostToolBridge>> {
        self.host_tools.read().ok().and_then(|g| g.clone())
    }

    pub fn set_mcp_bridge(&self, bridge: Arc<dyn McpToolBridge>) {
        if let Ok(mut guard) = self.mcp.write() {
            *guard = Some(bridge);
        }
    }

    pub fn set_shell_pty_executor(&self, exec: Arc<dyn ShellPtyExecutor>) {
        if let Ok(mut guard) = self.shell_pty.write() {
            *guard = Some(exec);
        }
    }

    pub fn shell_pty_executor(&self) -> Option<Arc<dyn ShellPtyExecutor>> {
        self.shell_pty.read().ok().and_then(|g| g.clone())
    }

    pub fn set_command_host(&self, host: Arc<dyn CommandHost>) {
        if let Ok(mut guard) = self.command_host.write() {
            *guard = Some(host);
        }
    }

    pub fn set_deploy_host(&self, host: Arc<dyn DeployHost>) {
        if let Ok(mut guard) = self.deploy.write() {
            *guard = Some(host);
        }
    }

    pub fn deploy_host(&self) -> Option<Arc<dyn DeployHost>> {
        self.deploy.read().ok().and_then(|g| g.clone())
    }

    /// Whether `name` runs here even when the turn's window hosts it: an MCP
    /// tool of a server with rules of its own ([`McpToolBridge::runs_in_core`]).
    pub fn runs_in_core(&self, name: &str) -> bool {
        name.starts_with(MCP_TOOL_PREFIX)
            && self.mcp_bridge().is_some_and(|mcp| mcp.runs_in_core(name))
    }

    pub fn command_host(&self) -> Option<Arc<dyn CommandHost>> {
        self.command_host.read().ok().and_then(|g| g.clone())
    }

    /// The host's MCP servers, for a pipeline that calls one with no model.
    pub fn mcp_bridge(&self) -> Option<Arc<dyn McpToolBridge>> {
        self.mcp.read().ok().and_then(|g| g.clone())
    }

    pub fn register_native(&mut self, tool: Arc<dyn NativeTool>) {
        let name = tool.meta().name.clone();
        self.native.insert(name, tool);
    }

    pub fn register_external_schema(&mut self, def: ToolDefinition, meta: ToolMeta) {
        self.external_schemas.insert(meta.name.clone(), (def, meta));
    }

    pub fn get_native(&self, name: &str) -> Option<Arc<dyn NativeTool>> {
        self.native.get(name).cloned()
    }

    pub fn has_tool(&self, name: &str) -> bool {
        self.native.contains_key(name)
            || self.external_schemas.contains_key(name)
            || self
                .host_bridge()
                .map(|h| h.definitions().iter().any(|(_, m)| m.name == name))
                .unwrap_or(false)
    }

    pub fn is_parallel_safe(&self, name: &str) -> bool {
        // Wherever it's hosted: the host bridge's tools (`delegate`, the
        // searches) say so in their own meta, like native ones.
        self.meta_for(name).is_some_and(|meta| meta.parallel_safe)
    }

    pub fn all_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .native
            .keys()
            .chain(self.external_schemas.keys())
            .cloned()
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// Metadata for a registered tool, wherever it is hosted.
    fn meta_for(&self, name: &str) -> Option<ToolMeta> {
        if let Some(tool) = self.native.get(name) {
            return Some(tool.meta());
        }
        if let Some((_, meta)) = self.external_schemas.get(name) {
            return Some(meta.clone());
        }
        self.host_bridge()?
            .definitions()
            .into_iter()
            .find_map(|(_, meta)| (meta.name == name).then_some(meta))
    }

    /// True when a turn running under `profile` may execute `name`.
    ///
    /// This is the execution-side twin of [`Self::offered_definitions`]: a
    /// model can name any tool it likes, so the loop has to refuse one that
    /// its profile would never have been offered. Lean-tier deferral is not
    /// applied here, because a deferred tool is reachable through `use_tool`.
    /// A name nothing registered is let through for `execute` to report.
    pub fn is_callable_in_profile(&self, name: &str, profile: ToolModeProfile) -> bool {
        if name.starts_with(MCP_TOOL_PREFIX) {
            return profile_allows_mcp(profile);
        }
        match self.meta_for(name) {
            Some(meta) => profile_allows_family(profile, &meta.family),
            None => true,
        }
    }

    /// The names of every registered tool in one of `families`.
    pub fn names_in_families(&self, families: &[&str]) -> HashSet<String> {
        let in_families = |meta: &ToolMeta| families.contains(&meta.family.as_str());
        let mut names: HashSet<String> = self
            .native
            .values()
            .map(|tool| tool.meta())
            .chain(self.external_schemas.values().map(|(_, meta)| meta.clone()))
            .filter(|meta| in_families(meta))
            .map(|meta| meta.name)
            .collect();
        if let Some(host) = self.host_bridge() {
            names.extend(
                host.definitions()
                    .into_iter()
                    .filter(|(_, meta)| in_families(meta))
                    .map(|(_, meta)| meta.name),
            );
        }
        names
    }

    /// Return the schemas offered directly to the model for `policy`.
    /// Deferred tools on `SmallLean` (whose family isn't yet loaded) are omitted
    /// from the direct tool list and reachable via `load_tools` / `use_tool`.
    pub fn offered_definitions(&self, policy: &ToolPolicy) -> Vec<ToolDefinition> {
        let mut out = Vec::new();
        for tool in self.native.values() {
            let meta = tool.meta();
            if self.is_directly_offered(&meta, policy) {
                out.push(tool.definition());
            }
        }
        if let Some(host) = self.host_bridge() {
            for (def, meta) in host.definitions() {
                if self.is_directly_offered(&meta, policy) {
                    out.push(def);
                }
            }
        }
        if policy.external_available {
            for (def, meta) in self.external_schemas.values() {
                if self.is_directly_offered(meta, policy) {
                    out.push(def.clone());
                }
            }
        }
        // One schema a name: a tool the host can run with no window is also
        // one the window answers while it is there.
        let mut seen = HashSet::new();
        out.retain(|def: &ToolDefinition| seen.insert(def.function.name.clone()));
        if profile_allows_mcp(policy.profile) {
            if let Some(mcp) = self.mcp_bridge() {
                for def in mcp.list_tools_sync() {
                    if let Some(allow) = &policy.allowlist {
                        if !allow.contains(&def.function.name) {
                            continue;
                        }
                    }
                    out.push(def);
                }
            }
        }
        out
    }

    /// Return all tool definitions belonging to a deferred family (used by `load_tools`).
    pub fn definitions_in_family(
        &self,
        family: &str,
        external_available: bool,
    ) -> Vec<ToolDefinition> {
        let mut out = Vec::new();
        for tool in self.native.values() {
            if tool.meta().family == family {
                out.push(tool.definition());
            }
        }
        if let Some(host) = self.host_bridge() {
            for (def, meta) in host.definitions() {
                if meta.family == family {
                    out.push(def);
                }
            }
        }
        if external_available {
            for (def, meta) in self.external_schemas.values() {
                if meta.family == family {
                    out.push(def.clone());
                }
            }
        }
        out
    }

    /// The distinct deferred family names.
    pub fn deferred_families(&self) -> BTreeSet<String> {
        let hosted = self
            .host_bridge()
            .map(|host| host.definitions())
            .unwrap_or_default();
        self.native
            .values()
            .map(|tool| tool.meta())
            .chain(hosted.into_iter().map(|(_, meta)| meta))
            .chain(self.external_schemas.values().map(|(_, meta)| meta.clone()))
            .filter(|meta| meta.deferred_on_lean)
            .map(|meta| meta.family)
            .collect()
    }

    /// The names of the tools `family` holds back on a deferring turn (its
    /// `deferred_on_lean` ones), sorted: what the prompt names beside the
    /// family, so a model can tell which family holds the tool it wants.
    pub fn deferred_tool_names(&self, family: &str) -> Vec<String> {
        let mut names: BTreeSet<String> = self
            .native
            .values()
            .map(|tool| tool.meta())
            .chain(self.external_schemas.values().map(|(_, meta)| meta.clone()))
            .filter(|meta| meta.deferred_on_lean && meta.family == family)
            .map(|meta| meta.name)
            .collect();
        if let Some(host) = self.host_bridge() {
            names.extend(
                host.definitions()
                    .into_iter()
                    .filter(|(_, meta)| meta.deferred_on_lean && meta.family == family)
                    .map(|(_, meta)| meta.name),
            );
        }
        names.into_iter().collect()
    }

    /// Execute a tool by name, dispatching to native Rust or `ctx.external`, and
    /// scrubbing any leaked secrets from the output via `ctx.redactor`.
    pub async fn execute(&self, name: &str, mut args: Value, ctx: &ToolExecContext) -> ToolOutput {
        use super::check3d_history as history;
        let history_key = (name == history::TOOL)
            .then(|| history::key_of(&ctx.session_id, ctx.workdir.as_deref(), &args))
            .flatten();
        if let Some(key) = &history_key {
            self.check3d_history.before(key, &mut args);
        }
        // A tool the Desktop WebView hosts for this turn runs there, even when
        // Rust has one of the same name: on Desktop the WebView's is the one
        // the user's settings, approvals and windows belong to, and Rust's is
        // what a turn with no WebView falls back to.
        let hosted = ctx
            .external
            .as_ref()
            .filter(|ext| ext.hosts(name) && !self.runs_in_core(name));
        let mut output = if let Some(ext) = hosted {
            forward_to_external(ext.as_ref(), name, args, ctx).await
        } else if name == "run_command" {
            crate::tools::native::interaction::execute_shell_command(
                args,
                ctx,
                self.shell_pty_executor(),
                self.command_host(),
                self.deploy_host(),
            )
            .await
        } else if name == super::deploy::DEPLOY_PUSH {
            super::native::deploy_push::execute(self.deploy_host().as_deref(), &args, ctx).await
        } else if let Some(tool) = self.native.get(name) {
            tool.execute(args, ctx).await
        } else if name.starts_with(MCP_TOOL_PREFIX) {
            match self.mcp_bridge() {
                Some(mcp) => {
                    let deploy = self.deploy_host();
                    super::mcp::execute(mcp.as_ref(), deploy.as_deref(), name, args, ctx).await
                }
                None => ToolOutput::err(format!("Error: MCP bridge unavailable for '{name}'")),
            }
        } else if let Some(host_out) = match self.host_bridge() {
            Some(host) => host.execute(name, args.clone(), ctx).await,
            None => None,
        } {
            host_out
        } else if let Some(ext) = ctx.external.as_ref().filter(|ext| ext.supports(name)) {
            forward_to_external(ext.as_ref(), name, args, ctx).await
        } else if self.external_schemas.contains_key(name) {
            // Registered, and hosted by the Desktop window, which is not there.
            ToolOutput::err(format!(
                "Error: '{name}' runs in the Haruspex window, which is not open."
            ))
        } else {
            ToolOutput::err(format!("Error: Unknown tool '{name}'"))
        };

        if let Some(key) = &history_key {
            self.check3d_history.after(key, &mut output);
        }
        // Always scrub secrets before any tool result enters history, DB, or EventBus.
        output.content = ctx.redactor.redact(&output.content);
        output
    }

    fn is_directly_offered(&self, meta: &ToolMeta, policy: &ToolPolicy) -> bool {
        if let Some(allow) = &policy.allowlist {
            if !allow.contains(&meta.name) {
                return false;
            }
        }
        if !profile_allows_family(policy.profile, &meta.family) {
            return false;
        }
        // A job gets a Code helper, or a tool that makes art, only by naming it.
        if matches!(
            meta.family.as_str(),
            CODE_HELPER_FAMILY | TEXTURE_TOOL_FAMILY | ASSET_TOOL_FAMILY
        ) && policy.profile == ToolModeProfile::Job
            && policy.allowlist.is_none()
        {
            return false;
        }
        if meta.deferred_on_lean
            && policy.holds_back(&meta.family)
            && !policy.loaded_families.contains(&meta.family)
        {
            return false;
        }
        true
    }
}

/// The family of a Code helper the host runs (`check_3d` with no window):
/// Code turns and jobs get it, as the window offers its helpers only in Code.
/// A Code turn gets it while Settings → Code → Helpers has it on
/// (`settings_gates::code_helpers_switched_off`); a job when its tool list
/// names it, whatever the switch says.
pub const CODE_HELPER_FAMILY: &str = "code_helper";

/// Which tool families a profile may use at all. Guests get the read-only
/// research families; Chat and Job turns never get the terminal. A job's model
/// makes no pictures, songs or speech (the window offers it none, and the
/// `speech` guide page says so); a pipeline that draws calls the tool itself.
/// The video editing tools are for a chat or a Code session, as the window
/// offers them; a Video sequence job calls what it needs itself.
/// Code helpers are for Code turns and jobs.
fn profile_allows_family(profile: ToolModeProfile, family: &str) -> bool {
    match profile {
        ToolModeProfile::Guest => matches!(family, "web" | "docs" | "core" | "deferred"),
        ToolModeProfile::Chat => !matches!(
            family,
            "shell"
                | CODE_HELPER_FAMILY
                | TEXTURE_TOOL_FAMILY
                | ASSET_TOOL_FAMILY
                | MODEL_3D_TOOL_FAMILY
                | DEPLOY_TOOL_FAMILY
        ),
        ToolModeProfile::Job => !matches!(
            family,
            "shell" | "media" | "video" | MODEL_3D_TOOL_FAMILY | DEPLOY_TOOL_FAMILY
        ),
        ToolModeProfile::Shell => !matches!(
            family,
            CODE_HELPER_FAMILY | "video" | MODEL_3D_TOOL_FAMILY | DEPLOY_TOOL_FAMILY
        ),
        ToolModeProfile::Code => true,
    }
}

/// MCP tools run only in the interactive owner profiles.
pub(crate) fn profile_allows_mcp(profile: ToolModeProfile) -> bool {
    matches!(
        profile,
        ToolModeProfile::Chat | ToolModeProfile::Code | ToolModeProfile::Shell
    )
}

/// The argument a forwarded call carries its turn's working folder under. The
/// WebView takes it back out before the tool sees its arguments.
pub const FORWARDED_WORKDIR_ARG: &str = "__haruspex_workdir";

/// The argument a forwarded call carries the turn's attachments under, as
/// `{"images": [data URL…], "audio": [hash…]}` (`ToolExecContext::user_images`
/// and `user_audio`): what "attached" names in a tool the WebView runs for a
/// turn it did not start. Left out when there are none; the WebView takes it
/// back out too.
pub const FORWARDED_ATTACHED_ARG: &str = "__haruspex_attached";

/// The family of `draw_texture`: for Code turns (while the session's Textures
/// helper is on), Shell turns with Full access, and a job whose tool list
/// names it.
pub const TEXTURE_TOOL_FAMILY: &str = "textures";

/// The family of `deploy_push`: for a Code turn that was given it
/// (`AgentTurnConfig::deploy_push`).
pub const DEPLOY_TOOL_FAMILY: &str = "deploy";

/// The family of `make_asset`, offered as `draw_texture` is, by the Sprites
/// and icons helper, while an image model is set up.
pub const ASSET_TOOL_FAMILY: &str = "assets";

/// The family of `generate_3d_model` and `rig_3d_model`, for Code turns only:
/// they write a project's files, and what checks a model is a Code helper.
pub const MODEL_3D_TOOL_FAMILY: &str = "3d_generation";

/// Run `name` in the Desktop WebView through `ext`, telling it the turn's
/// working folder: a turn the WebView did not start (a remote one, a job)
/// has no other way to say where its files go.
pub async fn forward_to_external(
    ext: &dyn ExternalToolDelegate,
    name: &str,
    mut args: Value,
    ctx: &ToolExecContext,
) -> ToolOutput {
    if let Some(map) = args.as_object_mut() {
        if let Some(dir) = &ctx.workdir {
            map.insert(
                FORWARDED_WORKDIR_ARG.into(),
                Value::String(dir.to_string_lossy().into_owned()),
            );
        }
        if !ctx.user_images.is_empty() || !ctx.user_audio.is_empty() {
            map.insert(
                FORWARDED_ATTACHED_ARG.into(),
                json!({ "images": ctx.user_images, "audio": ctx.user_audio }),
            );
        }
    }
    match ext
        .execute(&ctx.session_id, name, args, ctx.cancel.clone())
        .await
    {
        Ok(out) => out,
        // A tool's own failure already reads "Error: ...".
        Err(e) if e.trim_start().starts_with("Error:") => ToolOutput::err(e),
        Err(e) => ToolOutput::err(format!("Error: {e}")),
    }
}

/// Register the standard Desktop-only external WebView-hosted tool schemas
/// (`fs_write_document`, `fs_write_spreadsheet`, `fs_write_slides`).
/// The Desktop window's schema for `name`, for a host that also runs it
/// when no window is open (the office writers on the bundled Node).
pub fn default_external_schema(name: &str) -> Option<(ToolDefinition, ToolMeta)> {
    let mut registry = ToolRegistry::new();
    register_default_external_schemas(&mut registry);
    registry.external_schemas.remove(name)
}

pub fn register_default_external_schemas(registry: &mut ToolRegistry) {
    registry.register_external_schema(
        ToolDefinition::function(
            "fs_write_document",
            "Create a Word (.docx), PDF (.pdf), or LibreOffice (.odt) document from markdown. The path's extension picks the format; use .odt only when asked.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path ending in .docx, .pdf, or .odt." },
                    "content": { "type": "string", "description": "Full document as markdown (# / ## / ### headings, paragraphs, tables, lists, code, bold/italic, links, images)." },
                    "page_size": { "type": "string", "enum": ["letter", "a4", "legal"], "description": "Optional page size." },
                    "style": { "type": "string", "enum": ["plain", "report", "letter"], "description": "Document style: plain (default), report (blue headings), or letter (wide margins)." },
                    "title": { "type": "string", "description": "Optional title printed at the top." },
                    "toc": { "type": "boolean", "description": "Include a table of contents page." }
                },
                "required": ["path", "content"]
            }),
        ),
        ToolMeta {
            name: "fs_write_document".into(),
            family: "documents".into(),
            deferred_on_lean: false,
            parallel_safe: false,
        },
    );

    registry.register_external_schema(
        ToolDefinition::function(
            "fs_write_spreadsheet",
            "Create an Excel (.xlsx) or LibreOffice (.ods) spreadsheet from structured sheet rows. The path's extension picks the format.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path ending in .xlsx or .ods." },
                    "sheets": {
                        "type": "array",
                        "description": "Sheets to write, each with a name and 2D array of cell rows.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string" },
                                "rows": { "type": "array", "items": { "type": "array" } }
                            },
                            "required": ["name", "rows"]
                        }
                    }
                },
                "required": ["path", "sheets"]
            }),
        ),
        ToolMeta {
            name: "fs_write_spreadsheet".into(),
            family: "documents".into(),
            deferred_on_lean: true,
            parallel_safe: false,
        },
    );

    registry.register_external_schema(
        ToolDefinition::function(
            "fs_write_slides",
            "Create a PowerPoint (.pptx) or LibreOffice (.odp) slide deck from structured slides. The path's extension picks the format.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path ending in .pptx or .odp." },
                    "orientation": { "type": "string", "enum": ["landscape", "portrait"] },
                    "theme": { "type": "string", "enum": ["light", "dark", "bold", "warm", "calm"] },
                    "slides": {
                        "type": "array",
                        "description": "Ordered slides with title, subtitle, layout, bullets, table, chart, or image.",
                        "items": { "type": "object" }
                    }
                },
                "required": ["path", "slides"]
            }),
        ),
        ToolMeta {
            name: "fs_write_slides".into(),
            family: "documents".into(),
            deferred_on_lean: true,
            parallel_safe: false,
        },
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn video_editing_is_for_a_chat_or_a_code_session() {
        use super::{profile_allows_family, ToolModeProfile};
        assert!(profile_allows_family(ToolModeProfile::Chat, "video"));
        assert!(profile_allows_family(ToolModeProfile::Code, "video"));
        assert!(!profile_allows_family(ToolModeProfile::Job, "video"));
        assert!(!profile_allows_family(ToolModeProfile::Shell, "video"));
        assert!(!profile_allows_family(ToolModeProfile::Guest, "video"));
    }

    #[test]
    fn models_are_made_and_rigged_in_code_turns_only() {
        use super::{profile_allows_family, ToolModeProfile, MODEL_3D_TOOL_FAMILY};
        for profile in [
            ToolModeProfile::Chat,
            ToolModeProfile::Guest,
            ToolModeProfile::Job,
            ToolModeProfile::Shell,
        ] {
            assert!(!profile_allows_family(profile, MODEL_3D_TOOL_FAMILY));
        }
        assert!(profile_allows_family(
            ToolModeProfile::Code,
            MODEL_3D_TOOL_FAMILY
        ));
    }

    use super::*;
    use crate::tools::EXTERNAL_TOOL_NAMES;

    /// The names the WebView delegate answers to and the schemas registered
    /// for them are two lists: every current name needs a schema, or the
    /// model is never told the tool exists, and every schema needs a name, or
    /// the call has nowhere to go. `build_*` are retired names, kept callable
    /// and never offered.
    #[test]
    fn every_external_tool_has_a_schema_and_every_schema_a_tool() {
        let mut registry = ToolRegistry::new();
        register_default_external_schemas(&mut registry);
        let mut registered: Vec<&str> = registry
            .external_schemas
            .keys()
            .map(String::as_str)
            .collect();
        registered.sort_unstable();
        let mut current: Vec<&str> = EXTERNAL_TOOL_NAMES
            .iter()
            .copied()
            .filter(|name| !name.starts_with("build_"))
            .collect();
        current.sort_unstable();
        assert_eq!(registered, current);
    }

    /// A window that records the arguments each call reaches it with.
    #[derive(Default)]
    struct RecordingWindow(std::sync::Mutex<Vec<Value>>);

    #[async_trait]
    impl ExternalToolDelegate for RecordingWindow {
        fn supports(&self, _: &str) -> bool {
            true
        }

        async fn execute(
            &self,
            _: &str,
            _: &str,
            args: Value,
            _: CancellationToken,
        ) -> Result<ToolOutput, String> {
            self.0.lock().unwrap().push(args);
            Ok(ToolOutput::ok("done"))
        }
    }

    fn forwarding_ctx(images: &[&str], audio: &[&str]) -> ToolExecContext {
        ToolExecContext {
            descriptor: None,
            user_images: images.iter().map(|s| s.to_string()).collect(),
            user_audio: audio.iter().map(|s| s.to_string()).collect(),
            skills: None,
            session_id: "remote-1".into(),
            turn_id: "t".into(),
            profile: ToolModeProfile::Chat,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir: Some("/work".into()),
            interaction: Arc::new(crate::tools::HeadlessInteractionDelegate),
            external: None,
            screen: Arc::new(crate::tools::NoopScreenCaptureService),
            db: None,
            user_db: None,
            user_paths: None,
            bus: EventBus::default(),
            redactor: SecretRedactor::new(),
            cancel: CancellationToken::new(),
        }
    }

    /// A browser turn's attachments reach a tool the window runs for it, as
    /// its working folder does; a turn with none sends no empty lists.
    #[tokio::test]
    async fn a_forwarded_call_carries_the_turns_attachments() {
        let window = RecordingWindow::default();
        let ctx = forwarding_ctx(&["data:image/png;base64,AAAA"], &["abc123"]);
        forward_to_external(&window, "upscale_image", json!({"image": "attached"}), &ctx).await;
        let bare = forwarding_ctx(&[], &[]);
        forward_to_external(
            &window,
            "upscale_image",
            json!({"image": "attached"}),
            &bare,
        )
        .await;

        let calls = window.0.lock().unwrap();
        assert_eq!(
            calls[0],
            json!({
                "image": "attached",
                FORWARDED_WORKDIR_ARG: "/work",
                FORWARDED_ATTACHED_ARG: {
                    "images": ["data:image/png;base64,AAAA"],
                    "audio": ["abc123"]
                }
            })
        );
        assert_eq!(
            calls[1],
            json!({"image": "attached", FORWARDED_WORKDIR_ARG: "/work"})
        );
    }

    /// A host that can make speech itself, as the app does with no window.
    struct SpeechHost;

    #[async_trait]
    impl HostToolBridge for SpeechHost {
        fn definitions(&self) -> Vec<(ToolDefinition, ToolMeta)> {
            crate::tools::native::media_gen::generation_tool("generate_speech")
                .into_iter()
                .collect()
        }

        async fn execute(&self, _: &str, _: Value, _: &ToolExecContext) -> Option<ToolOutput> {
            None
        }
    }

    #[test]
    fn a_tool_the_host_and_the_window_both_run_is_offered_once() {
        let mut registry = ToolRegistry::new();
        crate::tools::native::media_gen::register_media_tools(&mut registry, std::env::temp_dir());
        registry.set_host_bridge(Arc::new(SpeechHost));
        let offered = |external_available: bool| {
            let policy = ToolPolicy {
                profile: ToolModeProfile::Chat,
                external_available,
                ..ToolPolicy::default()
            };
            let names: Vec<String> = registry
                .offered_definitions(&policy)
                .into_iter()
                .map(|def| def.function.name)
                .collect();
            (
                names.iter().filter(|n| *n == "generate_speech").count(),
                names.iter().any(|n| n == "generate_image"),
            )
        };
        // No window: the host's speech, and no pictures.
        assert_eq!(offered(false), (1, false));
        // A window: one schema for speech still, and the window's pictures.
        assert_eq!(offered(true), (1, true));
    }

    /// A host that runs a Code helper, as the app runs `check_3d`.
    struct HelperHost;

    #[async_trait]
    impl HostToolBridge for HelperHost {
        fn definitions(&self) -> Vec<(ToolDefinition, ToolMeta)> {
            vec![(
                ToolDefinition::function("check_3d", "Check a model.", json!({})),
                ToolMeta {
                    name: "check_3d".into(),
                    family: CODE_HELPER_FAMILY.into(),
                    deferred_on_lean: false,
                    parallel_safe: false,
                },
            )]
        }

        async fn execute(&self, _: &str, _: Value, _: &ToolExecContext) -> Option<ToolOutput> {
            None
        }
    }

    /// A host whose `delegate` may run beside another, as the app's does.
    struct DelegateHost;

    #[async_trait]
    impl HostToolBridge for DelegateHost {
        fn definitions(&self) -> Vec<(ToolDefinition, ToolMeta)> {
            vec![(
                ToolDefinition::function("delegate", "Hand off a task.", json!({})),
                ToolMeta {
                    name: "delegate".into(),
                    family: "core".into(),
                    deferred_on_lean: false,
                    parallel_safe: true,
                },
            )]
        }

        async fn execute(&self, _: &str, _: Value, _: &ToolExecContext) -> Option<ToolOutput> {
            None
        }
    }

    #[test]
    fn a_host_tool_runs_beside_others_when_its_meta_says_so() {
        // Two delegate calls in one step are meant to run at once; when the
        // registry only asked native tools and window schemas, they queued.
        let registry = ToolRegistry::new();
        registry.set_host_bridge(Arc::new(DelegateHost));
        assert!(registry.is_parallel_safe("delegate"));
        let helper = ToolRegistry::new();
        helper.set_host_bridge(Arc::new(HelperHost));
        assert!(!helper.is_parallel_safe("check_3d"));
        assert!(!registry.is_parallel_safe("no_such_tool"));
    }

    #[test]
    fn a_job_is_offered_a_code_helper_only_when_its_list_names_it() {
        let registry = ToolRegistry::new();
        registry.set_host_bridge(Arc::new(HelperHost));
        let offered = |profile, allowlist: Option<&[&str]>| {
            let policy = ToolPolicy {
                profile,
                allowlist: allowlist.map(|a| a.iter().map(|s| s.to_string()).collect()),
                ..ToolPolicy::default()
            };
            registry
                .offered_definitions(&policy)
                .iter()
                .any(|def| def.function.name == "check_3d")
        };
        assert!(offered(ToolModeProfile::Job, Some(&["check_3d"])));
        assert!(!offered(ToolModeProfile::Job, Some(&["fs_read_text"])));
        assert!(!offered(ToolModeProfile::Job, None));
        // A Code turn's switch is the settings gate's, not the registry's.
        assert!(offered(ToolModeProfile::Code, None));
        assert!(!offered(ToolModeProfile::Chat, None));
    }

    #[test]
    fn a_code_helper_is_for_code_turns_and_jobs_only() {
        use ToolModeProfile::*;
        for (profile, allowed) in [
            (Code, true),
            (Job, true),
            (Chat, false),
            (Shell, false),
            (Guest, false),
        ] {
            assert_eq!(
                profile_allows_family(profile, CODE_HELPER_FAMILY),
                allowed,
                "{profile:?}"
            );
        }
    }

    #[test]
    fn a_jobs_model_is_offered_no_media_tools_and_may_not_call_them() {
        let mut registry = ToolRegistry::new();
        crate::tools::native::media_gen::register_media_tools(&mut registry, std::env::temp_dir());
        registry.set_host_bridge(Arc::new(SpeechHost));
        let policy = |profile| ToolPolicy {
            profile,
            external_available: true,
            ..ToolPolicy::default()
        };
        let speech = |profile| {
            registry
                .offered_definitions(&policy(profile))
                .iter()
                .any(|def| def.function.name == "generate_speech")
        };
        assert!(!speech(ToolModeProfile::Job));
        assert!(speech(ToolModeProfile::Chat));
        assert!(!registry.is_callable_in_profile("generate_speech", ToolModeProfile::Job));
        assert!(registry.is_callable_in_profile("generate_speech", ToolModeProfile::Code));
    }

    /// A host whose `check_3d` echoes the last check it was handed, then
    /// sends a snapshot back as the window's and the browser's do.
    struct EchoCheck;

    #[async_trait]
    impl HostToolBridge for EchoCheck {
        fn definitions(&self) -> Vec<(ToolDefinition, ToolMeta)> {
            Vec::new()
        }

        async fn execute(
            &self,
            name: &str,
            args: Value,
            _: &ToolExecContext,
        ) -> Option<ToolOutput> {
            use crate::tools::check3d_history::{HISTORY_ARG, STATE_MARKER};
            (name == "check_3d").then(|| {
                let last = args.get(HISTORY_ARG).cloned();
                let n = last.as_ref().and_then(|l| l["n"].as_i64()).unwrap_or(0);
                ToolOutput::ok(format!(
                    "last: {}{STATE_MARKER}{{\"n\":{}}}",
                    last.map_or("absent".into(), |l| l.to_string()),
                    n + 1
                ))
            })
        }
    }

    #[tokio::test]
    async fn check_3d_gets_the_last_check_of_its_file_and_never_shows_the_snapshot() {
        let registry = ToolRegistry::new();
        registry.set_host_bridge(Arc::new(EchoCheck));
        let ctx = forwarding_ctx(&[], &[]);
        let run = |args: Value| registry.execute("check_3d", args, &ctx);
        let first = run(json!({ "path": "a.js" })).await;
        assert_eq!(first.content, "last: null");
        let second = run(json!({ "path": "a.js" })).await;
        assert_eq!(second.content, "last: {\"n\":1}");
        assert_eq!(run(json!({ "path": "b.js" })).await.content, "last: null");
        // The 3D delegate's final check is data, not a turn's check.
        let verdict = run(json!({ "path": "a.js", "verdict": true })).await;
        assert!(verdict.content.starts_with("last: absent"));
    }
}
