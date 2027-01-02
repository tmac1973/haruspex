//! The desktop's own commands for a browser on `/api/v1/rpc/{cmd}`
//! (`haruspex_core::http_api::HostRpc`): saved voices, notebook backups,
//! the notebooks' link check, diagnostics, Memory, semantic search, model
//! feedback reports, audio devices, the audio cache and the video tools,
//! which live in this crate
//! rather than in core. They run over a [`HostRpcEnv`]: the desktop app
//! builds one from its managed state, and a server builds its own.
//!
//! A call to a server the user runs (a probe, a model list, a toolchest or
//! Lemonade request) can name a stored API key as `haruspex-key-ref:<id>`
//! where the key would go, since a browser never holds key values. The key's
//! value goes in only when Settings holds that key for that very server
//! ([`haruspex_core::settings::key_saved_for`]), so a browser can use a key
//! where the desktop already sends it and nowhere else.
//!
//! A command that runs ffmpeg or melt uses the program paths stored in
//! Settings → Video editing, never ones the browser sends: core refuses
//! those settings from a browser, and a path is a program to run.
//!
//! A browser can't name a path on this computer, so the commands that read
//! or write a file take a staged file's id instead (`staging.rs`): the
//! browser uploads to `/api/v1/upload/staged` first, or downloads from
//! `/api/v1/media/staged/{id}` after.

use haruspex_core::events::CoreEvent;
use haruspex_core::http_api::{FolderArg, HostRpc, HostRpcAccess, HostRpcCaller, HostRpcFuture};
use haruspex_core::settings::SettingsSection;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use haruspex_core::models::DownloadProgress;

use super::integrations_rpc;
use super::mcp_rpc;
use super::project_files;
use super::skills_rpc::{self, SkillsRpc};
use super::staging;
use crate::app_toolchest::apps;
use crate::app_toolchest::existing;
use crate::app_toolchest::provision;
use crate::app_toolchest::publish;
use crate::app_toolchest::targets::{self, Deploy, UserFolders};
use crate::app_toolchest::upload;
use crate::app_toolchest::{access, status_of_saved};
use crate::code::checkpoints;
use crate::code::files;
use crate::code::git::{self, Place};
use crate::code::github_pr::ops as pr_ops;
use crate::code::github_pr::watch::PrHost;
use crate::code::project;
use crate::command_run::background::{BgProcess, CodeBgManager};
use crate::db::code_sessions::CodeSessionRow;
use crate::db::{InstanceDb, RestoreMode, UserDb};
use crate::host_tools::media::MediaHost;
use crate::image_engine::{EngineHost, ImageEngine};
use crate::mcp::core_bridge::SupervisorMcpBridge;
use crate::mcp::{McpInstaller, McpSupervisor};
use crate::models::ModelManager;
use crate::proxy::WebHandles;
use crate::server::LlamaServer;
use crate::tasks::BackgroundTasks;
use crate::video::binaries::BinaryOverrides;
use haruspex_core::rpc_args::{parse, to_json};
use haruspex_core::workspaces::check_folder;

/// What the host RPC commands run on: the services a desktop app or a
/// server keeps, and its folders.
pub trait HostRpcEnv: Send + Sync + 'static {
    fn db(&self) -> &InstanceDb;
    /// Where each user's own folder is, on a server with users.
    fn workspaces(&self) -> Option<haruspex_core::workspaces::Workspaces> {
        None
    }
    /// Each user's tables, for a command that reads or keeps a caller's own.
    fn scopes(&self) -> &haruspex_core::scope::UserScopes;
    fn models(&self) -> &ModelManager;
    fn llama(&self) -> &LlamaServer;
    /// What llama-server starts with: its folders, window and models.
    fn llama_host(&self) -> crate::server::Host;
    fn image_engine(&self) -> &ImageEngine;
    fn engine_host(&self) -> EngineHost;
    /// What hears voice input.
    fn speech_to_text(&self) -> &crate::stt::SpeechToText;
    /// What speaks conversations.
    fn pocket_tts(&self) -> &crate::pocket_tts::PocketTts;
    fn web(&self) -> &WebHandles;
    fn mcp(&self) -> &McpSupervisor;
    /// Installs MCP servers, one at a time, with a cancel.
    fn mcp_installer(&self) -> &McpInstaller;
    /// Hands core a running MCP server's tools.
    fn mcp_bridge(&self) -> Arc<SupervisorMcpBridge>;
    /// Core's event bus, for progress a browser follows.
    fn events(&self) -> haruspex_core::events::EventBus;
    fn chat_turns(&self) -> &Arc<haruspex_core::chat::ChatTurnService>;
    /// The background task registry, once it is set up.
    fn tasks(&self) -> Option<&BackgroundTasks>;
    fn media_host(&self) -> MediaHost;
    /// Where a download reports its progress.
    fn progress(&self) -> Arc<dyn Fn(DownloadProgress) + Send + Sync>;
    /// Where bundled resources live, when they are anywhere.
    fn resource_dir(&self) -> Option<PathBuf>;
    fn data_dir(&self) -> Result<PathBuf, String>;
    fn local_data_dir(&self) -> Result<PathBuf, String>;
    fn cache_dir(&self) -> Result<PathBuf, String>;
    /// The sound devices this computer has; none where nothing plays.
    fn audio_input_devices(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    fn audio_output_devices(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    /// Where a Code session's web pages are served to a browser
    /// (`crate::preview`); none where nothing serves them.
    fn preview(&self) -> Option<&crate::preview::PreviewServer> {
        None
    }
    /// What a Code session's pull request commands run over; none where
    /// nothing watches PRs.
    fn pr(&self) -> Option<PrHost> {
        None
    }
    /// The Code sessions' background commands.
    fn code_bg(&self) -> &CodeBgManager;
}

/// [`HostRpc`] over a [`HostRpcEnv`].
pub struct EnvHostRpc(pub Arc<dyn HostRpcEnv>);

/// The folder files on their way to or from a browser wait in.
/// Where MCP servers are installed: `<data>/mcp/servers`.
fn mcp_root(env: &dyn HostRpcEnv) -> Result<PathBuf, String> {
    Ok(mcp_rpc::servers_root_in(&env.data_dir()?))
}

/// The caller's own staging folder.
fn staging_dir(env: &dyn HostRpcEnv, caller: &HostRpcCaller) -> Result<PathBuf, String> {
    staging::user_dir_in(&env.cache_dir()?, caller.user_id.as_deref())
}

fn embed_dir(env: &dyn HostRpcEnv) -> Result<PathBuf, String> {
    Ok(crate::memory::embedder::cache_dir(&env.data_dir()?))
}

/// How a browser names a stored API key in a call ([`resolve_key`]).
const KEY_REF: &str = "haruspex-key-ref:";

/// The key a call to `url` carries: a value the browser sent as it is, or for
/// a [`KEY_REF`] the stored key's value, refused unless Settings holds that
/// key for `url`.
async fn resolve_key(
    db: &InstanceDb,
    url: &str,
    key: Option<String>,
) -> Result<Option<String>, String> {
    let Some(key) = key.filter(|k| !k.is_empty()) else {
        return Ok(None);
    };
    let Some(id) = key.strip_prefix(KEY_REF) else {
        return Ok(Some(key));
    };
    if !haruspex_core::settings::key_saved_for(db, id, url)? {
        return Err(format!(
            "That API key isn't saved for {}. Pair them in Settings on the computer Haruspex runs on.",
            url.trim()
        ));
    }
    crate::host_tools::media::api_key(db, id)
        .await
        .map(Some)
        .ok_or_else(|| "The API key has no value on the computer Haruspex runs on.".to_string())
}

/// Whether Settings pairs key `id` with OpenRouter: the OpenRouter server as
/// Settings → Inference saves it, or an image or video model on the
/// `openrouter` backend. Only then does a browser's reference to it reach
/// openrouter.ai, so a key saved for another service never goes there.
fn openrouter_key_saved(db: &InstanceDb, id: &str) -> Result<bool, String> {
    use crate::host_tools::media::image_openrouter::OPENROUTER_BASE;
    if haruspex_core::settings::key_saved_for(db, id, OPENROUTER_BASE)? {
        return Ok(true);
    }
    let on_openrouter = |key: &str| {
        crate::host_tools::media::setting(db, key)
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|all| {
                all.iter().any(|e| {
                    e.get("backend").and_then(Value::as_str) == Some("openrouter")
                        && e.get("keyId").and_then(Value::as_str) == Some(id)
                })
            })
    };
    Ok(on_openrouter("imageModels") || on_openrouter("videoModels"))
}

/// `GET /v1/key` on OpenRouter for a browser: the key's credits and limits,
/// as OpenRouter answers. `key` is a reference to a key Settings pairs with
/// OpenRouter ([`openrouter_key_saved`]), or a value the browser holds.
async fn openrouter_key_status(db: &InstanceDb, key: &str) -> Result<Value, String> {
    use crate::host_tools::media::image_openrouter::OPENROUTER_BASE;
    let key = match key.strip_prefix(KEY_REF) {
        Some(id) => {
            if !openrouter_key_saved(db, id)? {
                return Err(
                    "That API key isn't saved for OpenRouter. Pair them in Settings on the computer Haruspex runs on."
                        .to_string(),
                );
            }
            crate::host_tools::media::api_key(db, id)
                .await
                .ok_or("The API key has no value on the computer Haruspex runs on.")?
        }
        None => key.to_string(),
    };
    if key.trim().is_empty() {
        return Err("Select an API key first.".to_string());
    }
    let client = crate::proxy::apply_proxy(
        reqwest::Client::builder().timeout(std::time::Duration::from_secs(20)),
        stored_proxy(db).as_ref(),
    )?
    .build()
    .map_err(|e| e.to_string())?;
    let res = client
        .get(format!("{OPENROUTER_BASE}/v1/key"))
        .bearer_auth(key.trim())
        .header("HTTP-Referer", "https://github.com/tmac1973/haruspex")
        .header("X-Title", "Haruspex")
        .send()
        .await
        .map_err(|e| format!("Could not reach OpenRouter: {e}"))?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if !status.is_success() {
        let detail: String = text.chars().take(300).collect();
        return Err(format!(
            "OpenRouter key check failed ({}): {detail}",
            status.as_u16()
        ));
    }
    serde_json::from_str(&text).map_err(|e| format!("OpenRouter's answer isn't JSON: {e}"))
}

/// A server call's failure, as JSON the window turns back into a `ComfyError`.
fn comfy_err(e: crate::comfy::ComfyError) -> String {
    serde_json::to_string(&e).unwrap_or_else(|_| "The request failed.".to_string())
}

/// The ffmpeg and melt Settings → Video editing chose, from the stored settings.
fn stored_overrides(db: &InstanceDb) -> BinaryOverrides {
    crate::host_tools::media::job_media::video_overrides(db)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckpointPlanArgs {
    session_id: String,
    at: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckpointRewindArgs {
    session_id: String,
    at: i64,
    restore: bool,
    #[serde(default)]
    overwrite: Vec<String>,
}

/// A conversation's generated pictures by hash (`image_rehydrate_local`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RehydrateLocal {
    conversation_id: String,
    hashes: Vec<String>,
}

#[derive(Deserialize)]
struct VoiceId {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VoiceRefText {
    id: String,
    ref_text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VoiceAddUpload {
    upload: String,
    name: String,
    consent: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VoiceTranscribeUpload {
    upload: String,
    /// Settings → Audio → Speech model, and the caller's own Spoken language.
    #[serde(default)]
    model: crate::stt::SpeechModel,
    #[serde(default)]
    language: String,
}

/// Settings → Audio → Conversation voice.
#[derive(Deserialize)]
struct PocketDownload {
    voice: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinksCheck {
    notebook_id: String,
    urls: Vec<String>,
}

#[derive(Deserialize)]
struct Upload {
    upload: String,
}

#[derive(Deserialize)]
struct RestoreUpload {
    upload: String,
    mode: RestoreMode,
}

#[derive(Deserialize)]
struct McpLogs {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct McpInstall {
    entry_id: String,
    server_id: String,
}

#[derive(Deserialize)]
struct McpServers {
    servers: Vec<Value>,
    /// The page's id, for the event (`CoreEvent::SettingsChanged`).
    #[serde(default)]
    by: Option<String>,
}

#[derive(Deserialize)]
struct McpBrowserSignIn {
    id: String,
    /// The page's `location.origin`, where the answer comes back.
    origin: String,
}

#[derive(Deserialize)]
struct OAuthPaste {
    url: String,
}

#[derive(Deserialize)]
struct SecretKey {
    key: String,
}

#[derive(Deserialize)]
struct SecretValue {
    key: String,
    value: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct McpSetupStep {
    server_id: String,
    step: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct McpServerId {
    server_id: String,
}

#[derive(Deserialize)]
struct Lines {
    lines: Vec<String>,
}

#[derive(Deserialize)]
struct MemoryPage {
    offset: i64,
    limit: i64,
    filter: Option<String>,
}

#[derive(Deserialize)]
struct MemoryEdit {
    id: String,
    content: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MemoryPairs {
    min_similarity: f32,
    limit: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MemoryMerge {
    keep_id: String,
    delete_ids: Vec<String>,
    content: String,
}

#[derive(Deserialize)]
struct EmbedPending {
    limit: i64,
}

#[derive(Deserialize)]
struct FeedbackExport {
    summary: String,
    reports: Vec<Value>,
}

#[derive(Deserialize)]
struct Shims {
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerProbe {
    base_url: String,
    api_key: Option<String>,
}

#[derive(Deserialize)]
struct ServerCall {
    call: crate::comfy::ComfyCall,
}

#[derive(Deserialize)]
struct CallId {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActiveModel {
    #[serde(default)]
    preferred_filename: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ContextFit {
    model_id: String,
    vram_mb: Option<u64>,
    mtp: Option<bool>,
    mmproj_on_cpu: Option<bool>,
    ram_offload: Option<bool>,
    parallel: Option<u32>,
    kv_cache_quant: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelId {
    model_id: String,
}

#[derive(Deserialize)]
struct ModelFile {
    filename: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EngineStart {
    model_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ComfyServer {
    base_url: String,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    family: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeyOnly {
    #[serde(default)]
    api_key: String,
}

#[derive(Deserialize)]
struct ServerAction {
    action: String,
}

/// The chat the user left, to distil now (`memory_extract_now`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeftChat {
    conversation_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationMemory {
    conversation_id: String,
    #[serde(default)]
    enabled: bool,
}

#[derive(Deserialize)]
struct TaskOwner {
    #[serde(default)]
    owner: Option<String>,
}

/// `preview_serve`: a page of a Code session's, relative to its folder. The
/// folder is the session's own, read from the caller's tables: a browser
/// can't name one.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewServeArgs {
    session_id: String,
    path: String,
}

/// `code_bg_status`: a Code session's background commands, or with no
/// `owner` those of every session of the caller's.
#[derive(Deserialize)]
struct BgOwner {
    #[serde(default)]
    owner: Option<String>,
}

#[derive(Deserialize)]
struct BgTail {
    id: String,
    #[serde(default)]
    bytes: Option<u64>,
}

/// `code_session_read_file`: a file in a Code session's folder, relative to
/// it. The folder is the session's own, as for [`PreviewServeArgs`].
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionFileArgs {
    session_id: String,
    path: String,
}

/// The most of one file a browser is sent: plenty to read, not a memory event.
const MAX_FILE_CHARS: usize = 1_000_000;

/// `code_checkout_find`.
#[derive(Deserialize)]
struct CheckoutFind {
    repo: String,
    roots: Vec<String>,
}

const COMMANDS: &[(&str, HostRpcAccess)] = &[
    ("voices_list", HostRpcAccess::Read),
    ("image_rehydrate_local", HostRpcAccess::Drive),
    ("voice_set_ref_text", HostRpcAccess::Drive),
    ("voice_delete", HostRpcAccess::Drive),
    ("voice_add_upload", HostRpcAccess::Drive),
    // Push-to-talk from a browser: its recording, as text.
    ("voice_transcribe_upload", HostRpcAccess::Drive),
    // Settings → Audio → Conversation voice, with the caller's own voices.
    // Kyutai's cloning model is too big for an upload: an administrator puts
    // it in place (docs/server.md).
    ("pocket_tts_status", HostRpcAccess::Read),
    ("pocket_tts_download", HostRpcAccess::Drive),
    ("pocket_tts_voice_copy", HostRpcAccess::Drive),
    // Notebooks → ⋯ → Check links: through Settings → Network's proxy as
    // stored, never one the browser names.
    ("notebook_links_check", HostRpcAccess::Drive),
    ("notebook_backup_stage", HostRpcAccess::Drive),
    ("notebook_backup_inspect_upload", HostRpcAccess::Drive),
    ("notebook_backup_restore_upload", HostRpcAccess::Drive),
    ("get_diagnostics", HostRpcAccess::Read),
    ("mcp_server_logs", HostRpcAccess::Read),
    // The rest of Logs. On a server with users they are an admin's
    // (`LOG_READS`, `INSTANCE_CHANGES`), but for the search counters.
    ("get_search_stats", HostRpcAccess::Read),
    ("get_app_logs", HostRpcAccess::Read),
    ("get_tts_logs", HostRpcAccess::Read),
    ("speech_to_text_logs", HostRpcAccess::Read),
    ("whisper_video_logs", HostRpcAccess::Read),
    ("comfy_logs", HostRpcAccess::Read),
    ("get_llama_crash_log", HostRpcAccess::Read),
    ("reset_lifetime_search_stats", HostRpcAccess::Drive),
    ("clear_app_logs", HostRpcAccess::Drive),
    ("clear_server_logs", HostRpcAccess::Drive),
    ("clear_tts_logs", HostRpcAccess::Drive),
    ("speech_to_text_clear_logs", HostRpcAccess::Drive),
    ("whisper_video_clear_logs", HostRpcAccess::Drive),
    ("image_engine_clear_logs", HostRpcAccess::Drive),
    ("comfy_clear_logs", HostRpcAccess::Drive),
    ("mcp_clear_server_logs", HostRpcAccess::Drive),
    ("clear_llama_crash_log", HostRpcAccess::Drive),
    // Settings → MCP servers (`mcp_rpc.rs`): servers are named by id, and
    // what starts comes from Settings as stored.
    ("mcp_catalog", HostRpcAccess::Read),
    ("mcp_runtimes_available", HostRpcAccess::Read),
    ("mcp_installed_manifests", HostRpcAccess::Read),
    ("mcp_update_status", HostRpcAccess::Read),
    ("mcp_server_status", HostRpcAccess::Read),
    ("mcp_connection_info", HostRpcAccess::Read),
    ("mcp_list_tools", HostRpcAccess::Read),
    ("mcp_install_server", HostRpcAccess::Drive),
    ("mcp_cancel_install", HostRpcAccess::Drive),
    ("mcp_uninstall_server", HostRpcAccess::Drive),
    ("mcp_start_server", HostRpcAccess::Drive),
    // A sign-in for the browser that asks: its consent page goes back to it,
    // and the answer to the owner API's callback (oauth_redirect.rs).
    ("mcp_remote_sign_in_start", HostRpcAccess::Drive),
    ("mcp_remote_sign_in_wait", HostRpcAccess::Drive),
    ("mcp_remote_sign_in_cancel", HostRpcAccess::Drive),
    ("mcp_remote_sign_out", HostRpcAccess::Drive),
    ("oauth_sign_in_paste", HostRpcAccess::Drive),
    ("mcp_stop_server", HostRpcAccess::Drive),
    ("mcp_servers_save", HostRpcAccess::Drive),
    ("mcp_run_setup_command", HostRpcAccess::Drive),
    // Settings → Code → App Toolchest: finding one at an address, and how
    // the connection to it stands.
    ("app_toolchest_probe", HostRpcAccess::Drive),
    ("app_toolchest_status", HostRpcAccess::Read),
    // The secret store, write-only: a browser saves or deletes a secret (a
    // token it was given) and never reads one back. Keys stay in the
    // namespaces the window may write, and on a server with users a user's
    // own go under their prefix and the rest are an admin's to change
    // (`secrets::key_for_caller`).
    ("secret_available", HostRpcAccess::Read),
    ("secret_store_kind", HostRpcAccess::Read),
    ("secret_set", HostRpcAccess::Drive),
    ("secret_delete", HostRpcAccess::Drive),
    ("feedback_redact", HostRpcAccess::Read),
    ("memory_model_present", HostRpcAccess::Read),
    ("memory_count", HostRpcAccess::Read),
    ("memory_list", HostRpcAccess::Read),
    ("memory_similar_pairs", HostRpcAccess::Read),
    ("memory_download_model", HostRpcAccess::Drive),
    ("memory_unload_model", HostRpcAccess::Drive),
    ("memory_extract_now", HostRpcAccess::Drive),
    ("memory_extract_cancel", HostRpcAccess::Drive),
    ("memory_update", HostRpcAccess::Drive),
    ("memory_delete", HostRpcAccess::Drive),
    ("memory_delete_all", HostRpcAccess::Drive),
    ("memory_merge", HostRpcAccess::Drive),
    ("notebook_semantic_status", HostRpcAccess::Read),
    ("notebook_embed_pending", HostRpcAccess::Drive),
    ("agent_feedback_list", HostRpcAccess::Read),
    ("agent_feedback_clear", HostRpcAccess::Drive),
    ("agent_feedback_export_stage", HostRpcAccess::Read),
    ("list_audio_input_devices", HostRpcAccess::Read),
    ("list_audio_output_devices", HostRpcAccess::Read),
    ("audio_cache_size", HostRpcAccess::Read),
    ("audio_cache_clear", HostRpcAccess::Drive),
    ("whisper_video_model_path", HostRpcAccess::Read),
    ("video_binaries_status", HostRpcAccess::Read),
    ("video_encoders_test", HostRpcAccess::Drive),
    ("media_shims_set", HostRpcAccess::Drive),
    ("probe_inference_server", HostRpcAccess::Drive),
    ("server_models_list", HostRpcAccess::Drive),
    ("speech_server_models", HostRpcAccess::Drive),
    ("toolchest_json", HostRpcAccess::Drive),
    ("lemonade_json", HostRpcAccess::Drive),
    ("ace_json", HostRpcAccess::Drive),
    ("lemonade_catalogue", HostRpcAccess::Read),
    ("comfy_cancel", HostRpcAccess::Drive),
    ("conversation_memory_cursor", HostRpcAccess::Read),
    ("conversation_set_memory_enabled", HostRpcAccess::Drive),
    // Settings → Search → Browser-assisted: the browser here, looked for by
    // the path in Settings as stored. It is run to ask its version, so a
    // page can't name one.
    ("search_browser_version", HostRpcAccess::Read),
    // Settings → Inference: the local models and the local server.
    ("list_models", HostRpcAccess::Read),
    ("get_active_model_path", HostRpcAccess::Read),
    ("get_models_dir", HostRpcAccess::Read),
    ("context_fit_ceiling", HostRpcAccess::Read),
    ("models_ram_offload_context", HostRpcAccess::Read),
    ("hardware_detect", HostRpcAccess::Read),
    ("download_status", HostRpcAccess::Read),
    ("get_server_status", HostRpcAccess::Read),
    ("get_server_logs", HostRpcAccess::Read),
    ("download_model", HostRpcAccess::Drive),
    ("cancel_download", HostRpcAccess::Drive),
    ("delete_model", HostRpcAccess::Drive),
    ("llama_server_action", HostRpcAccess::Drive),
    // Settings → Image generation → Bundled engine.
    ("image_engine_status", HostRpcAccess::Read),
    ("image_engine_logs", HostRpcAccess::Read),
    ("image_models", HostRpcAccess::Read),
    ("image_upscaler", HostRpcAccess::Read),
    ("image_engine_start", HostRpcAccess::Drive),
    ("image_engine_stop", HostRpcAccess::Drive),
    ("image_model_download", HostRpcAccess::Drive),
    ("image_model_delete", HostRpcAccess::Drive),
    ("image_upscaler_download", HostRpcAccess::Drive),
    ("image_upscaler_delete", HostRpcAccess::Drive),
    // Settings → Image and Music generation's test buttons, and ComfyUI
    // model installs.
    ("image_test_generation", HostRpcAccess::Drive),
    ("image_test_stop", HostRpcAccess::Drive),
    ("music_test_generation", HostRpcAccess::Drive),
    ("music_test_stop", HostRpcAccess::Drive),
    ("sound_test_generation", HostRpcAccess::Drive),
    ("sound_test_stop", HostRpcAccess::Drive),
    ("comfy_json", HostRpcAccess::Drive),
    ("comfy_model_catalogue", HostRpcAccess::Read),
    ("comfy_can_install_directly", HostRpcAccess::Drive),
    ("comfy_install_direct", HostRpcAccess::Drive),
    // Settings → Inference → OpenRouter's Test key, and the image and video
    // models' probes: the key's status, with the saved key.
    ("openrouter_key_status", HostRpcAccess::Drive),
    // Settings → Integrations (`integrations_rpc.rs`): each caller's own
    // email and calendar accounts, read with their own passwords.
    ("email_list_providers", HostRpcAccess::Read),
    ("email_forget_session", HostRpcAccess::Drive),
    ("email_test_connection", HostRpcAccess::Drive),
    ("email_test_smtp", HostRpcAccess::Drive),
    ("dav_discover_collections", HostRpcAccess::Drive),
    ("google_sign_out", HostRpcAccess::Drive),
    // Home's cards and the Review email dialog: accounts are named by id and
    // used as the caller saved them.
    ("email_list_recent", HostRpcAccess::Read),
    ("email_open", HostRpcAccess::Read),
    ("email_reply_context", HostRpcAccess::Read),
    ("email_pictures", HostRpcAccess::Read),
    ("email_cancel", HostRpcAccess::Read),
    ("email_mark_read", HostRpcAccess::Drive),
    ("email_trash", HostRpcAccess::Drive),
    ("email_send", HostRpcAccess::Drive),
    ("email_part_stage_upload", HostRpcAccess::Drive),
    ("email_part_drop", HostRpcAccess::Drive),
    ("dav_list_events", HostRpcAccess::Read),
    ("dav_contact_addresses", HostRpcAccess::Read),
    ("weather_fetch", HostRpcAccess::Read),
    // The GitHub and Google Calendar tools Home's cards and File as GitHub
    // issue call with no model.
    ("mcp_call_tool", HostRpcAccess::Drive),
    // Background tasks: their cards, Stop, and the notices a chat or Code
    // session takes when it opens in the browser.
    ("task_list", HostRpcAccess::Read),
    ("task_cancel", HostRpcAccess::Drive),
    // Code's web preview: a session's page, on this server's own origin.
    ("preview_serve", HostRpcAccess::Drive),
    // A Code session's PR badge (`code::github_pr::ops`), in the caller's
    // own sessions. Auto-fix's turns are taken where Auto-fix runs (the
    // window, or the server's `AutoFixer`), never by a browser.
    ("code_pr_get", HostRpcAccess::Read),
    ("code_pr_link", HostRpcAccess::Drive),
    ("code_pr_find", HostRpcAccess::Drive),
    ("code_pr_unlink", HostRpcAccess::Drive),
    ("code_pr_set_auto_merge", HostRpcAccess::Drive),
    ("code_pr_set_auto_fix", HostRpcAccess::Drive),
    ("code_pr_poll_now", HostRpcAccess::Drive),
    // Rewind to here: what it would put back, and doing it.
    ("code_checkpoint_plan", HostRpcAccess::Drive),
    ("code_checkpoint_rewind", HostRpcAccess::Drive),
    // The commands a session runs in the background: its header's list of
    // them, one's output, and Stop. A turn starts them, never a browser.
    ("code_bg_status", HostRpcAccess::Read),
    ("code_bg_tail", HostRpcAccess::Read),
    ("code_bg_stop", HostRpcAccess::Drive),
    ("code_bg_stop_owner", HostRpcAccess::Drive),
    // A file name clicked in a session, for the read-only viewer.
    ("code_session_read_file", HostRpcAccess::Read),
    // The session's folder, for the browser's file list. A download goes to
    // `/api/v1/code-session/<id>/download`.
    ("code_session_list_files", HostRpcAccess::Read),
    // The GitHub requests editor: whether a fix can run here, and opening
    // folders to its sandbox, which on Windows asks the person at that
    // computer. Home's Work on this looks for a checkout too.
    ("command_sandbox_probe", HostRpcAccess::Read),
    ("command_sandbox_grant_toolchains", HostRpcAccess::Admin),
    ("code_checkout_find", HostRpcAccess::Drive),
    // New project in the New session dialog. Core has checked its folder
    // (`folder_arg`).
    ("code_project_create", HostRpcAccess::Drive),
    // The Code header's branch menu and a fork's worktree, in a folder core
    // has checked.
    ("code_git_status", HostRpcAccess::Read),
    ("code_git_branches", HostRpcAccess::Read),
    ("code_git_switch", HostRpcAccess::Drive),
    ("code_git_create_branch", HostRpcAccess::Drive),
    ("code_git_worktree_remove", HostRpcAccess::Drive),
    // The App Toolchest app a project deploys to: making one, new git access
    // to it, and forgetting it.
    ("deploy_target_get", HostRpcAccess::Read),
    ("deploy_templates", HostRpcAccess::Read),
    ("deploy_apps", HostRpcAccess::Read),
    ("deploy_folder", HostRpcAccess::Read),
    ("deploy_repository_create", HostRpcAccess::Drive),
    ("deploy_adopt", HostRpcAccess::Drive),
    ("deploy_provision_start", HostRpcAccess::Drive),
    ("deploy_provision_retry", HostRpcAccess::Drive),
    ("deploy_provision_cancel", HostRpcAccess::Drive),
    ("deploy_state", HostRpcAccess::Read),
    ("deploy_publish", HostRpcAccess::Drive),
    ("deploy_publish_cancel", HostRpcAccess::Drive),
    ("deploy_changes", HostRpcAccess::Read),
    ("deploy_push", HostRpcAccess::Drive),
    ("deploy_reconnect", HostRpcAccess::Drive),
    ("deploy_target_forget", HostRpcAccess::Drive),
];

/// The argument of `cmd` that names a folder ([`HostRpc::folder_arg`]).
fn folder_arg(cmd: &str) -> Option<FolderArg> {
    match cmd {
        "code_project_create" => Some(FolderArg::NewIn {
            parent: "parent",
            name: "name",
        }),
        // A new project with an app, or with no `name` a folder that is there.
        "deploy_provision_start" => Some(FolderArg::NewIn {
            parent: "folder",
            name: "name",
        }),
        "deploy_folder" | "deploy_repository_create" | "deploy_adopt" => {
            Some(FolderArg::At("folder"))
        }
        "code_git_status" | "code_git_branches" | "code_git_switch" | "code_git_create_branch" => {
            Some(FolderArg::At("folder"))
        }
        "code_git_worktree_remove" => Some(FolderArg::At("path")),
        _ => None,
    }
}

impl HostRpc for EnvHostRpc {
    fn access(&self, cmd: &str) -> Option<HostRpcAccess> {
        let own = COMMANDS.iter().find(|(c, _)| *c == cmd).map(|(_, a)| *a);
        own.or_else(|| skills_rpc::access(cmd))
            .or_else(|| project_files::access(cmd))
    }

    fn folder_arg(&self, cmd: &str) -> Option<FolderArg> {
        folder_arg(cmd)
            .or_else(|| skills_rpc::folder_arg(cmd))
            .or_else(|| project_files::folder_arg(cmd))
    }

    fn call(&self, cmd: &str, args: Value, caller: HostRpcCaller) -> HostRpcFuture {
        let env = self.0.clone();
        let cmd = cmd.to_string();
        Box::pin(async move {
            if skills_rpc::access(&cmd).is_some() {
                return skills(&*env)?.call(&cmd, args, caller).await;
            }
            if project_files::access(&cmd).is_some() {
                return project_files::call(&cmd, args, checked_folder(&caller)?).await;
            }
            call(env, &cmd, args, caller).await
        })
    }
}

/// What the skills commands run on.
fn skills(env: &dyn HostRpcEnv) -> Result<SkillsRpc, String> {
    Ok(SkillsRpc {
        db: env.db().clone(),
        scopes: env.scopes().clone(),
        data: env.data_dir()?,
        home: crate::env_util::home_dir(),
        workspaces: env.workspaces(),
    })
}

/// The folder core checked for this call, never one from its arguments.
fn checked_folder(caller: &HostRpcCaller) -> Result<String, String> {
    caller
        .folder
        .as_ref()
        .map(|f| f.to_string_lossy().into_owned())
        .ok_or_else(|| "That folder wasn't checked.".to_string())
}

/// The first of `roots` that is a checkout of `repo`, among those the caller
/// may work in.
async fn find_checkout(
    env: &dyn HostRpcEnv,
    caller: &HostRpcCaller,
    a: CheckoutFind,
) -> Result<Value, String> {
    let held = match (env.workspaces(), caller.user_id.as_deref()) {
        (Some(places), Some(id)) => places.roots_for(env.db(), id)?,
        _ => None,
    };
    let data = env.data_dir()?;
    tokio::task::spawn_blocking(move || to_json(checkout_among(a, &data, held.as_deref())))
        .await
        .map_err(|e| format!("The task stopped: {e}"))?
}

/// [`find_checkout`], for someone held to `held`. A folder they may not work
/// in is passed over, so the answer never says what is in it.
fn checkout_among(a: CheckoutFind, data: &Path, held: Option<&[PathBuf]>) -> Option<String> {
    let mut roots = a.roots;
    roots.retain(|r| check_folder(r, data, held).is_ok());
    crate::code::checkout::find(&a.repo, &roots)
}

/// Only folders of this computer's own are checked for a browser.
fn not_wsl(distro: Option<&str>) -> Result<(), String> {
    match distro {
        Some(_) => Err("A project in WSL can't be deployed from a browser yet.".into()),
        None => Ok(()),
    }
}

/// Where git runs for `caller` in a folder core checked, which is on this
/// computer itself.
fn git_place(
    env: &dyn HostRpcEnv,
    caller: &HostRpcCaller,
    wsl_distro: Option<&str>,
) -> Result<Place, String> {
    if wsl_distro.is_some() {
        return Err("A project in WSL can't be reached from a browser yet.".into());
    }
    UserFolders {
        workspaces: env.workspaces(),
        hidden: vec![env.data_dir()?, env.cache_dir()?],
    }
    .place_for(env.db(), caller.user_id.as_deref())
}

/// What the deploy commands run over, for `caller`.
/// `access` decides what they may do.
fn deploy(env: &dyn HostRpcEnv, caller: &HostRpcCaller) -> Result<Deploy, String> {
    // An admin's device that doesn't administer the server: `access` goes by
    // the person.
    if own_caller(caller).is_some() && !access::is_held(env.db(), caller.user_id.as_deref())? {
        return Err(ADMINS_ONLY.into());
    }
    Ok(Deploy {
        scopes: env.scopes().clone(),
        mcp: env.mcp().clone(),
        data_dir: env.data_dir()?,
        user: caller.user_id.clone(),
        folders: UserFolders {
            workspaces: env.workspaces(),
            hidden: vec![env.data_dir()?, env.cache_dir()?],
        },
    })
}

/// What the PR commands run over, where PRs are watched.
fn pr_host(env: &dyn HostRpcEnv) -> Result<PrHost, String> {
    env.pr()
        .ok_or_else(|| "Pull requests are watched in the Haruspex window on that computer.".into())
}

/// The caller's session `id` and its folder on this computer. The folder is
/// the one saved with the session, never one the browser names.
fn session_folder(user: &UserDb, id: &str) -> Result<(CodeSessionRow, String), String> {
    let session = user
        .load_code_session(id)
        .map_err(|_| "That Code session isn't here.".to_string())?;
    let folder =
        haruspex_core::wsl_path::session_folder(&session.root, session.wsl_distro.as_deref())?;
    let folder = folder.to_string_lossy().into_owned();
    Ok((session, folder))
}

fn checkpoint_plan(user: &UserDb, a: &CheckpointPlanArgs) -> Result<Value, String> {
    let (session, folder) = session_folder(user, &a.session_id)?;
    to_json(checkpoints::plan(user, &session.id, a.at, &folder)?)
}

fn checkpoint_rewind(user: &UserDb, a: &CheckpointRewindArgs) -> Result<Value, String> {
    let (session, folder) = session_folder(user, &a.session_id)?;
    if session.read_only {
        return Err("A read-only session can't rewind; fork it instead.".into());
    }
    to_json(checkpoints::rewind(
        user,
        &session.id,
        a.at,
        &folder,
        a.restore,
        &a.overwrite,
    )?)
}

/// `procs` without those of sessions that aren't the caller's.
fn own_processes(user: &UserDb, mut procs: Vec<BgProcess>) -> Vec<BgProcess> {
    procs.retain(|p| user.load_code_session(&p.owner).is_ok());
    procs
}

/// The background command `id`, when a session of the caller's started it.
fn own_process(bg: &CodeBgManager, user: &UserDb, id: &str) -> Result<BgProcess, String> {
    own_processes(user, bg.status(None))
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| "That background command isn't here.".to_string())
}

/// The text of `a.path` in the caller's session `a.session_id`.
async fn session_file(user: UserDb, a: SessionFileArgs) -> Result<Value, String> {
    let (_, folder) = session_folder(&user, &a.session_id)?;
    let mut content = crate::fs_tools::text::fs_read_text_full(folder, a.path.clone()).await?;
    let cut = content.char_indices().nth(MAX_FILE_CHARS).map(|(at, _)| at);
    if let Some(at) = cut {
        content.truncate(at);
    }
    Ok(json!({ "path": a.path, "content": content, "truncated": cut.is_some() }))
}

/// `f` on the caller's tables, off the async threads.
async fn blocking(
    user: UserDb,
    f: impl FnOnce(&UserDb) -> Result<Value, String> + Send + 'static,
) -> Result<Value, String> {
    tokio::task::spawn_blocking(move || f(&user))
        .await
        .map_err(|e| format!("The task stopped: {e}"))?
}

/// The background task registry, once it is set up.
/// The address of `a.path` in the caller's session `a.session_id`, on the
/// owner API's origin.
fn preview_serve(
    preview: &crate::preview::PreviewServer,
    user: &UserDb,
    who: Option<&str>,
    a: &PreviewServeArgs,
) -> Result<Value, String> {
    let session = user
        .load_code_session(&a.session_id)
        .map_err(|_| "That Code session isn't here.".to_string())?;
    if session.wsl_distro.is_some() {
        return Err("Previews don't work for WSL folders yet.".into());
    }
    let key = crate::preview::user_session_key(who, &session.id);
    let served = preview.map(&key, &session.root, &a.path)?;
    Ok(json!({ "url": served.web_path() }))
}

fn tasks(env: &dyn HostRpcEnv) -> Result<&BackgroundTasks, String> {
    env.tasks()
        .ok_or_else(|| "Background tasks aren't ready yet.".to_string())
}

/// Settings → Network's proxy as stored: what a download a browser asks for
/// goes through, never one the browser names.
pub fn stored_proxy(db: &InstanceDb) -> Option<crate::proxy::ProxyConfig> {
    crate::host_tools::media::setting(db, "proxy").and_then(|v| serde_json::from_value(v).ok())
}

/// A bundled image engine download (a model's files, or the upscaler) for a
/// browser, in a task of its own as [`download_model`] is.
async fn image_download(env: Arc<dyn HostRpcEnv>, id: Option<String>) -> Result<Value, String> {
    let proxy = stored_proxy(env.db());
    let task = tokio::spawn(async move {
        let sink = env.progress();
        let models = env.models();
        match id {
            Some(id) => crate::image_models::image_model_download(&*sink, models, id, proxy).await,
            None => crate::image_models::image_upscaler_download(&*sink, models, proxy).await,
        }
    });
    task.await
        .map_err(|e| format!("The download stopped: {e}"))??;
    Ok(Value::Null)
}

/// A local model download for a browser. It runs in a task of its own, so a
/// browser that closes or reloads mid-download doesn't stop it: the page
/// finds it again through `download_status`. It goes through Settings →
/// Network's proxy as stored, never one the browser names.
async fn download_model(env: Arc<dyn HostRpcEnv>, model_id: String) -> Result<Value, String> {
    let slot = env.models().begin_download(&format!("llm:{model_id}"))?;
    env.models().set_proxy(stored_proxy(env.db())).await;
    let task = tokio::spawn(async move {
        let _slot = slot;
        let sink = env.progress();
        env.models().download_model(&*sink, &model_id).await
    });
    let path = task
        .await
        .map_err(|e| format!("The download stopped: {e}"))??;
    to_json(path.to_string_lossy().to_string())
}

/// The browser that browser-assisted searches run in, as it names itself
/// ("Chromium 156.0.8078.159"), or `None` when there is none.
async fn search_browser_version(db: &InstanceDb) -> Option<String> {
    let path = crate::host_tools::media::text_setting(db, "browserPath");
    let found = crate::proxy::detect_browser(Some(path)).await;
    found.ok().map(|browser| browser.version)
}

/// Settings → Inference's Start, Restart and Stop Server, for a browser.
async fn llama_server_action(env: &dyn HostRpcEnv, action: &str) -> Result<Value, String> {
    match action {
        "start" | "restart" => to_json(
            crate::server::restart_from_settings(&env.llama_host(), env.llama(), env.db()).await?,
        ),
        "stop" => {
            env.llama().stop().await?;
            Ok(Value::Null)
        }
        other => Err(format!("Unknown server action: {other}")),
    }
}

/// Commands that change what the instance runs for everyone: its MCP
/// servers, their installs, sign-ins and setup commands. On a server with
/// users only an admin may run them (#1782), as only an admin's turns may
/// run commands (#1802), but for [`OWN_SERVER_CHANGES`] on the caller's own
/// servers.
const INSTANCE_CHANGES: &[&str] = &[
    "mcp_install_server",
    "mcp_cancel_install",
    "mcp_uninstall_server",
    "mcp_start_server",
    "mcp_stop_server",
    "mcp_servers_save",
    "mcp_run_setup_command",
    "mcp_remote_sign_in_start",
    "mcp_remote_sign_in_wait",
    "mcp_remote_sign_in_cancel",
    "mcp_remote_sign_out",
    // The probe reaches addresses on the server's own network, and the
    // connection it is about is the admins'.
    "app_toolchest_probe",
    "reset_lifetime_search_stats",
    "clear_app_logs",
    "clear_server_logs",
    "clear_tts_logs",
    "speech_to_text_clear_logs",
    "whisper_video_clear_logs",
    "image_engine_clear_logs",
    "comfy_clear_logs",
    "mcp_clear_server_logs",
    "clear_llama_crash_log",
];

/// Logs of what the server did for everyone, which on a server with users
/// only an admin reads.
const LOG_READS: &[&str] = &[
    "get_app_logs",
    "get_tts_logs",
    "speech_to_text_logs",
    "whisper_video_logs",
    "comfy_logs",
    "get_llama_crash_log",
];

const ADMINS_ONLY: &str = "Only an admin can change this: it applies to everyone on this server.";

/// Of [`INSTANCE_CHANGES`], the ones someone who isn't an admin runs on the
/// remote servers they added for themselves (`mcp_rpc::save_own_servers`):
/// saving their list, and connecting, stopping, signing in to and out of one
/// of theirs. Each handler checks the server is theirs.
const OWN_SERVER_CHANGES: &[&str] = &[
    "mcp_start_server",
    "mcp_stop_server",
    "mcp_servers_save",
    "mcp_remote_sign_in_start",
    "mcp_remote_sign_in_wait",
    "mcp_remote_sign_in_cancel",
    "mcp_remote_sign_out",
];

/// Why `caller` may not sign in to or out of server `id`: someone who isn't
/// an admin does so only on their own servers.
fn not_their_sign_in(
    caller: &HostRpcCaller,
    db: &InstanceDb,
    file: impl FnOnce() -> Result<UserDb, String>,
    id: &str,
) -> Result<(), String> {
    if own_caller(caller).is_some()
        && !haruspex_core::tools::mcp::access::is_own_server(db, &file()?, id)
    {
        return Err(format!("You have no MCP server '{id}' of your own"));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GitFolder {
    #[serde(default)]
    wsl_distro: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GitBranch {
    branch: String,
    #[serde(default)]
    from: Option<String>,
    #[serde(default)]
    wsl_distro: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmailPartUpload {
    upload: String,
    name: String,
    mime: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct McpToolCall {
    id: String,
    name: String,
    #[serde(default)]
    arguments: Option<serde_json::Map<String, Value>>,
}

/// The tools a page calls with no model: on GitHub (either entry) Home's
/// card and File as GitHub issue, on Google Calendar the meetings card. Any
/// other call goes through a turn, whose approval this would skip.
const GITHUB_PAGE_TOOLS: &[&str] = &[
    "get_me",
    "search_repositories",
    "list_issues",
    "issue_read",
    "search_pull_requests",
    "list_label",
    "issue_write",
    "add_issue_comment",
];
const CALENDAR_PAGE_TOOLS: &[&str] = &["list_events"];

/// Whether a page may call `tool` on server `id`, one of the `servers` its
/// user may use. Someone who isn't an admin keeps to the tools left on.
fn may_call_tool(servers: &[Value], id: &str, tool: &str, admin: bool) -> Result<(), String> {
    let text = |s: &Value, path: &str| s.pointer(path).and_then(Value::as_str).map(str::to_string);
    let server = servers
        .iter()
        .find(|s| text(s, "/id").as_deref() == Some(id))
        .ok_or("That MCP server isn't shared with you.")?;
    if server.get("enabled").and_then(Value::as_bool) != Some(true) {
        return Err("That MCP server is off.".into());
    }
    let (kind, entry) = (
        text(server, "/source/kind"),
        text(server, "/source/entryId"),
    );
    let allowed = match (kind.as_deref(), entry.as_deref()) {
        (Some("catalog"), Some("github")) | (Some("remote"), Some("github-hosted")) => {
            GITHUB_PAGE_TOOLS
        }
        (Some("remote"), Some("google-calendar")) => CALENDAR_PAGE_TOOLS,
        _ => &[],
    };
    if !allowed.contains(&tool) {
        return Err("This server's tools run in a turn only.".into());
    }
    let off = server
        .get("toolEnabled")
        .and_then(|t| t.get(tool))
        .and_then(Value::as_bool)
        == Some(false);
    if off && !admin {
        return Err("An admin turned that tool off.".into());
    }
    Ok(())
}

/// Commands that read one MCP server, named by `id`: its log can hold what
/// it did with an admin's account, so on a server with users someone who
/// isn't an admin reads only a server an admin shared, or their own.
const SERVER_READS: &[&str] = &[
    "mcp_server_logs",
    "mcp_server_status",
    "mcp_connection_info",
    "mcp_list_tools",
];

/// Whether `id` is the App Toolchest connection, and `caller` someone who may
/// only deploy to it: they read whether it runs and the tools they may use.
fn reads_deploy_server(id: &str, caller: &HostRpcCaller, db: &InstanceDb) -> bool {
    let server = haruspex_core::tools::mcp::access::deploy_server(db, caller.user_id.as_deref());
    !caller.admin && server.as_deref() == Some(id)
}

/// Why `caller` may not read the server `cmd` names in `args`, when they may
/// not (`access::server_usable`).
fn hidden_server(
    cmd: &str,
    args: &Value,
    caller: &HostRpcCaller,
    db: &InstanceDb,
    file: &UserDb,
) -> Option<String> {
    if !SERVER_READS.contains(&cmd) || caller.admin {
        return None;
    }
    let id = args.get("id").and_then(Value::as_str).unwrap_or_default();
    if reads_deploy_server(id, caller, db) {
        return (cmd == "mcp_server_logs")
            .then(|| "Only an admin can read App Toolchest's log.".to_string());
    }
    (!haruspex_core::tools::mcp::access::server_usable(db, caller.user_id.as_deref(), file, id))
        .then(|| "That MCP server isn't shared with you.".to_string())
}

/// Why `caller` may not run `cmd`, when they may not.
fn refused(cmd: &str, caller: &HostRpcCaller) -> Option<String> {
    if LOG_READS.contains(&cmd) && own_caller(caller).is_some() {
        return Some("Only an admin can read this log: it covers everyone on this server.".into());
    }
    (INSTANCE_CHANGES.contains(&cmd)
        && !OWN_SERVER_CHANGES.contains(&cmd)
        && own_caller(caller).is_some())
    .then(|| ADMINS_ONLY.to_string())
}

/// The caller, when they are a server user who isn't an admin: one whose MCP
/// changes reach only their own servers.
fn own_caller(caller: &HostRpcCaller) -> Option<&str> {
    caller.user_id.as_deref().filter(|_| !caller.admin)
}

/// Where a key `user` names is kept when it is one of their own servers'
/// tokens, `mcp:<server id>:remoteToken`: under their prefix, so it can't
/// reach anyone else's, the instance's included. `None` for any other key.
fn own_server_key(user: &str, key: &str) -> Option<Result<String, String>> {
    let rest = key.strip_prefix("mcp:")?;
    let (id, which) = rest.rsplit_once(':')?;
    Some(if which != crate::mcp::server_config::REMOTE_TOKEN_KEY {
        Err(ADMINS_ONLY.into())
    } else {
        mcp_rpc::check_id(id)
            .and_then(|()| crate::mcp::server_config::own_secret_key(Some(user), id, which))
    })
}

async fn call(
    env: Arc<dyn HostRpcEnv>,
    cmd: &str,
    args: Value,
    caller: HostRpcCaller,
) -> Result<Value, String> {
    if let Some(why) = refused(cmd, &caller) {
        return Err(why);
    }
    let e: &dyn HostRpcEnv = &*env;
    let db = e.db();
    if integrations_rpc::COMMANDS.contains(&cmd) {
        let on = integrations_rpc::On {
            db,
            user: &e.scopes().get(caller.user_id.as_deref())?.db,
            caller: &caller,
            proxy: stored_proxy(db),
        };
        return integrations_rpc::call(cmd, args, on).await;
    }
    // The caller's own file, for the MCP servers they added themselves.
    let own_file = || e.scopes().get(caller.user_id.as_deref()).map(|s| s.db);
    if SERVER_READS.contains(&cmd) && own_caller(&caller).is_some() {
        if let Some(why) = hidden_server(cmd, &args, &caller, db, &own_file()?) {
            return Err(why);
        }
    }
    // The caller's own tables: their cached pictures and sounds.
    let user = || e.scopes().get(caller.user_id.as_deref()).map(|s| s.db);
    // The caller's own folder: their voices, notebook files and caches.
    let user_dir = || {
        e.scopes()
            .get(caller.user_id.as_deref())
            .map(|s| s.paths.root)
    };
    let voices_root = || user_dir().map(|d| crate::voices::voices_dir_in(&d));
    // The media tools as the caller: what they make is theirs.
    let media = || {
        e.scopes()
            .get(caller.user_id.as_deref())
            .map(|s| e.media_host().for_scope(&s))
    };
    // The caller, whose background tasks are the ones they reach.
    let who = caller.user_id.as_deref();
    match cmd {
        "task_list" => {
            let a: TaskOwner = parse(args)?;
            to_json(tasks(e)?.for_user(who).list(a.owner.as_deref()))
        }
        "task_cancel" => {
            let a: CallId = parse(args)?;
            to_json(tasks(e)?.for_user(who).cancel(&a.id))
        }
        "code_pr_get" => {
            let a: pr_ops::CodePrSessionArgs = parse(args)?;
            to_json(pr_ops::get(&pr_host(e)?, who, &a.session_id)?)
        }
        "code_pr_link" => to_json(pr_ops::link_url(&pr_host(e)?, who, parse(args)?).await?),
        "code_pr_find" => to_json(pr_ops::find_open(&pr_host(e)?, who, parse(args)?).await?),
        "code_pr_unlink" => {
            let a: pr_ops::CodePrSessionArgs = parse(args)?;
            to_json(pr_ops::unlink(&pr_host(e)?, who, &a.session_id)?)
        }
        "code_pr_set_auto_merge" => {
            to_json(pr_ops::auto_merge(&pr_host(e)?, who, parse(args)?).await?)
        }
        "code_pr_set_auto_fix" => to_json(pr_ops::auto_fix(&pr_host(e)?, who, parse(args)?)?),
        "code_pr_poll_now" => {
            let a: pr_ops::CodePrSessionArgs = parse(args)?;
            to_json(pr_ops::poll_now(&pr_host(e)?, who, &a.session_id)?)
        }
        "code_checkpoint_plan" => {
            let a: CheckpointPlanArgs = parse(args)?;
            blocking(user()?, move |db| checkpoint_plan(db, &a)).await
        }
        "code_checkpoint_rewind" => {
            let a: CheckpointRewindArgs = parse(args)?;
            blocking(user()?, move |db| checkpoint_rewind(db, &a)).await
        }
        "code_bg_status" => {
            let a: BgOwner = parse(args)?;
            to_json(own_processes(
                &user()?,
                e.code_bg().status(a.owner.as_deref()),
            ))
        }
        "code_bg_tail" => {
            let a: BgTail = parse(args)?;
            let proc = own_process(e.code_bg(), &user()?, &a.id)?;
            to_json(e.code_bg().tail(&proc.id, a.bytes)?)
        }
        "code_bg_stop" => {
            let a: CallId = parse(args)?;
            let proc = own_process(e.code_bg(), &user()?, &a.id)?;
            to_json(e.code_bg().stop(&proc.id).await?)
        }
        "code_bg_stop_owner" => {
            let a: BgOwner = parse(args)?;
            let procs = own_processes(&user()?, e.code_bg().status(a.owner.as_deref()));
            match a.owner.filter(|_| !procs.is_empty()) {
                Some(owner) => to_json(e.code_bg().stop_owner(&owner).await),
                None => to_json(0),
            }
        }
        "code_session_read_file" => session_file(user()?, parse(args)?).await,
        "code_session_list_files" => {
            let a: files::CodeFolderListArgs = parse(args)?;
            let roots = match (e.workspaces(), caller.user_id.as_deref()) {
                (Some(places), Some(id)) => places.roots_for(db, id)?,
                _ => None,
            };
            let data = e.data_dir()?;
            blocking(user()?, move |user| {
                let (_, folder) = session_folder(user, &a.session_id)?;
                let root = check_folder(&folder, &data, roots.as_deref())?;
                let path = a.path.as_deref().unwrap_or("");
                to_json(files::list(&root, path, a.show_hidden.unwrap_or(false))?)
            })
            .await
        }
        "code_project_create" => {
            let mut a: project::CodeProjectCreateArgs = parse(args)?;
            a.parent = checked_folder(&caller)?;
            if a.wsl_distro.is_some() {
                return Err("A project in WSL can't be made from a browser yet.".into());
            }
            to_json(project::create(&a).await?)
        }
        "code_git_status" => {
            let a: GitFolder = parse(args)?;
            let place = git_place(e, &caller, a.wsl_distro.as_deref())?;
            to_json(git::status_in(&place, &checked_folder(&caller)?).await?)
        }
        "code_git_branches" => {
            let a: GitFolder = parse(args)?;
            let place = git_place(e, &caller, a.wsl_distro.as_deref())?;
            to_json(git::branches_in(&place, &checked_folder(&caller)?).await?)
        }
        "code_git_switch" => {
            let a: GitBranch = parse(args)?;
            let place = git_place(e, &caller, a.wsl_distro.as_deref())?;
            git::switch_in(&place, &checked_folder(&caller)?, &a.branch).await?;
            Ok(Value::Null)
        }
        "code_git_create_branch" => {
            let a: GitBranch = parse(args)?;
            let place = git_place(e, &caller, a.wsl_distro.as_deref())?;
            let (folder, from) = (checked_folder(&caller)?, a.from.as_deref());
            git::create_branch_in(&place, &folder, &a.branch, from).await?;
            Ok(Value::Null)
        }
        "code_git_worktree_remove" => {
            let a: GitFolder = parse(args)?;
            let place = git_place(e, &caller, a.wsl_distro.as_deref())?;
            to_json(git::remove_worktree_in(&place, &checked_folder(&caller)?).await?)
        }
        "email_part_stage_upload" => {
            let a: EmailPartUpload = parse(args)?;
            let path = staging::path_in(&staging_dir(e, &caller)?, &a.upload)?;
            let bytes = std::fs::read(&path).map_err(|e| format!("Can't read the upload: {e}"))?;
            let _ = std::fs::remove_file(&path);
            let owner = caller.user_id.as_deref();
            to_json(crate::email::parts::stage(owner, &a.name, &a.mime, bytes)?)
        }
        "mcp_call_tool" => {
            let a: McpToolCall = parse(args)?;
            let who = caller.user_id.as_deref();
            let servers =
                haruspex_core::tools::mcp::access::servers_json_for(db, who, &own_file()?);
            may_call_tool(&servers, &a.id, &a.name, caller.admin || who.is_none())?;
            let asks = false;
            to_json(
                e.mcp()
                    .call_tool(&a.id, &a.name, a.arguments, None, None, asks)
                    .await?,
            )
        }
        "deploy_target_get" => {
            let a: targets::DeploySessionArgs = parse(args)?;
            to_json(targets::get(&deploy(e, &caller)?, &a.session_id).await?)
        }
        "deploy_templates" => to_json(provision::templates(&deploy(e, &caller)?).await?),
        "deploy_apps" => to_json(apps::mine(&deploy(e, &caller)?).await?),
        "deploy_folder" => {
            let mut a: existing::DeployFolderArgs = parse(args)?;
            a.folder = checked_folder(&caller)?;
            not_wsl(a.wsl_distro.as_deref())?;
            to_json(existing::look(&deploy(e, &caller)?, &a).await?)
        }
        "deploy_repository_create" => {
            let mut a: existing::DeployFolderArgs = parse(args)?;
            a.folder = checked_folder(&caller)?;
            not_wsl(a.wsl_distro.as_deref())?;
            to_json(existing::create_repository(&deploy(e, &caller)?, &a).await?)
        }
        "deploy_adopt" => {
            let mut a: existing::DeployAdoptArgs = parse(args)?;
            a.folder = checked_folder(&caller)?;
            not_wsl(a.wsl_distro.as_deref())?;
            to_json(existing::adopt(&deploy(e, &caller)?, &a).await?)
        }
        "deploy_provision_start" => {
            let mut a: provision::DeployProvisionArgs = parse(args)?;
            a.folder = checked_folder(&caller)?;
            not_wsl(a.wsl_distro.as_deref())?;
            to_json(provision::start(&deploy(e, &caller)?, a).await?)
        }
        "deploy_provision_retry" => {
            let a: provision::DeployOperationArgs = parse(args)?;
            to_json(provision::retry(&deploy(e, &caller)?, &a.id).await?)
        }
        "deploy_provision_cancel" => {
            let a: provision::DeployOperationArgs = parse(args)?;
            to_json(provision::cancel(&deploy(e, &caller)?, &a.id).await?)
        }
        "deploy_state" => {
            let a: targets::DeploySessionArgs = parse(args)?;
            to_json(publish::state(&deploy(e, &caller)?, &a.session_id).await?)
        }
        "deploy_publish" => {
            let a: publish::DeployPublishArgs = parse(args)?;
            to_json(publish::publish(&deploy(e, &caller)?, a).await?)
        }
        "deploy_publish_cancel" => {
            let a: provision::DeployOperationArgs = parse(args)?;
            to_json(publish::cancel(&deploy(e, &caller)?, &a.id)?)
        }
        "deploy_changes" => {
            let a: targets::DeploySessionArgs = parse(args)?;
            to_json(upload::changes(&deploy(e, &caller)?, &a.session_id).await?)
        }
        "deploy_push" => {
            let a: upload::DeployPushArgs = parse(args)?;
            to_json(upload::push(&deploy(e, &caller)?, a).await?)
        }
        "deploy_reconnect" => {
            let a: targets::DeploySessionArgs = parse(args)?;
            to_json(targets::reconnect(&deploy(e, &caller)?, &a.session_id).await?)
        }
        "deploy_target_forget" => {
            let a: targets::DeploySessionArgs = parse(args)?;
            to_json(targets::forget(&deploy(e, &caller)?, &a.session_id).await?)
        }
        "preview_serve" => {
            let a: PreviewServeArgs = parse(args)?;
            let Some(preview) = e.preview() else {
                return Err("That computer serves no web previews.".into());
            };
            to_json(preview_serve(preview, &user()?, who, &a)?)
        }
        "list_models" => to_json(e.models().list_models().await),
        "get_active_model_path" => {
            let a: ActiveModel = parse(args)?;
            to_json(crate::models::get_active_model_path(
                e.models(),
                a.preferred_filename,
            ))
        }
        "get_models_dir" => to_json(crate::models::get_models_dir(e.models())),
        "context_fit_ceiling" => {
            let a: ContextFit = parse(args)?;
            to_json(crate::models::context_fit_ceiling(
                e.models(),
                a.model_id,
                a.vram_mb,
                a.mtp,
                a.mmproj_on_cpu,
                a.ram_offload,
                a.parallel,
                a.kv_cache_quant,
            ))
        }
        "models_ram_offload_context" => {
            let a: ContextFit = parse(args)?;
            to_json(crate::models::models_ram_offload_context(
                &a.model_id,
                a.vram_mb,
                a.mtp,
                a.mmproj_on_cpu,
                a.parallel,
                a.kv_cache_quant,
            ))
        }
        "command_sandbox_probe" => to_json(crate::command_sandbox::command_sandbox_probe().await),
        "command_sandbox_grant_toolchains" => {
            to_json(crate::command_sandbox::command_sandbox_grant_toolchains().await?)
        }
        "code_checkout_find" => find_checkout(e, &caller, parse(args)?).await,
        "search_browser_version" => to_json(search_browser_version(db).await),
        "hardware_detect" => to_json(crate::hardware::detect(&e.engine_host().sidecars).await),
        "download_status" => to_json(crate::models::download_status(e.models())),
        "get_server_status" => to_json(e.llama().get_status().await),
        "get_server_logs" => to_json(e.llama().get_logs().await),
        "download_model" => {
            let a: ModelId = parse(args)?;
            download_model(env.clone(), a.model_id).await
        }
        "cancel_download" => {
            e.models().cancel_download().await;
            Ok(Value::Null)
        }
        "delete_model" => {
            let a: ModelFile = parse(args)?;
            e.models().delete_model(&a.filename).await?;
            Ok(Value::Null)
        }
        "llama_server_action" => {
            let a: ServerAction = parse(args)?;
            llama_server_action(e, &a.action).await
        }
        "image_engine_status" => {
            let engine = e.image_engine();
            to_json(crate::image_engine::ImageEngineStatus {
                status: engine.status().await,
                model: engine.loaded_model().await,
                available: crate::image_engine::available(e.resource_dir().as_deref()),
            })
        }
        "image_engine_logs" => to_json(e.image_engine().logs().await),
        "image_models" => to_json(crate::image_models::image_models(e.models())),
        "image_upscaler" => to_json(crate::image_models::image_upscaler(e.models())),
        "image_engine_start" => {
            let a: EngineStart = parse(args)?;
            e.image_engine()
                .start(&e.engine_host(), e.models().models_dir(), &a.model_id)
                .await
                .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "image_engine_stop" => {
            e.image_engine().stop().await;
            Ok(Value::Null)
        }
        "image_model_download" => {
            let a: CallId = parse(args)?;
            image_download(env.clone(), Some(a.id)).await
        }
        "image_model_delete" => {
            let a: CallId = parse(args)?;
            crate::image_models::image_model_delete(e.models(), a.id).await?;
            Ok(Value::Null)
        }
        "image_upscaler_download" => image_download(env.clone(), None).await,
        "image_test_generation" => {
            let a: CallId = parse(args)?;
            to_json(
                crate::host_tools::media::image::test_generation(&media()?, (db, &user()?), &a.id)
                    .await?,
            )
        }
        "image_test_stop" => {
            let a: CallId = parse(args)?;
            let key = crate::host_tools::media::test_runs::image_key(&a.id);
            to_json(crate::host_tools::media::test_runs::stop(&key))
        }
        "music_test_stop" => to_json(crate::host_tools::media::test_runs::stop(
            crate::host_tools::media::test_runs::MUSIC,
        )),
        "music_test_generation" => {
            to_json(crate::host_tools::media::music::test_clip(&media()?, (db, &user()?)).await?)
        }
        "sound_test_generation" => {
            let a: CallId = parse(args)?;
            let (host, db, user) = (media()?, db.clone(), user()?);
            // In a task of its own: a page that closes mid-test would
            // otherwise leave the job on the server, never deleted.
            let task = tokio::spawn(async move {
                crate::host_tools::media::sound::test_sound(&host, (&db, &user), &a.id).await
            });
            to_json(task.await.map_err(|e| format!("The test stopped: {e}"))??)
        }
        "sound_test_stop" => {
            let a: CallId = parse(args)?;
            let key = crate::host_tools::media::test_runs::sound_key(&a.id);
            to_json(crate::host_tools::media::test_runs::stop(&key))
        }
        "openrouter_key_status" => {
            let a: KeyOnly = parse(args)?;
            openrouter_key_status(db, &a.api_key).await
        }
        "comfy_model_catalogue" => to_json(crate::comfy_models::comfy_model_catalogue()),
        "comfy_can_install_directly" => {
            let a: ComfyServer = parse(args)?;
            let key = resolve_key(db, &a.base_url, a.api_key).await?;
            to_json(
                crate::comfy_models::comfy_can_install_directly(
                    a.base_url,
                    key.unwrap_or_default(),
                )
                .await,
            )
        }
        "comfy_install_direct" => {
            let a: ComfyServer = parse(args)?;
            let key = resolve_key(db, &a.base_url, a.api_key)
                .await?
                .unwrap_or_default();
            let proxy = stored_proxy(db);
            let env = env.clone();
            // In a task of its own, as the other downloads: a browser that
            // closes doesn't stop it.
            let task = tokio::spawn(async move {
                let sink = env.progress();
                crate::comfy_models::comfy_install_direct(
                    &*sink,
                    env.models(),
                    a.base_url,
                    key,
                    a.family,
                    proxy,
                )
                .await
            });
            to_json(
                task.await
                    .map_err(|e| format!("The install stopped: {e}"))??,
            )
        }
        "image_upscaler_delete" => {
            crate::image_models::image_upscaler_delete(e.models()).await?;
            Ok(Value::Null)
        }
        "voices_list" => to_json(crate::voices::list(&voices_root()?)),
        "image_rehydrate_local" => {
            let a: RehydrateLocal = parse(args)?;
            crate::image_cache::store::rehydrate_local(&user()?, &a.conversation_id, &a.hashes)
                .and_then(to_json)
        }
        "voice_set_ref_text" => {
            let a: VoiceRefText = parse(args)?;
            crate::voices::set_ref_text(&voices_root()?, &a.id, &a.ref_text).and_then(to_json)
        }
        "voice_delete" => {
            let a: VoiceId = parse(args)?;
            let deleted = e.pocket_tts().delete_voice(&voices_root()?, &a.id);
            deleted.map(|()| Value::Null)
        }
        "voice_add_upload" => {
            let a: VoiceAddUpload = parse(args)?;
            let path = staging::path_in(&staging_dir(e, &caller)?, &a.upload)?;
            let voice = crate::voices::add_file(
                &e.media_host().transcriber,
                &voices_root()?,
                path.to_string_lossy().into_owned(),
                a.name,
                a.consent,
                stored_overrides(db),
            )
            .await?;
            let _ = std::fs::remove_file(&path);
            to_json(voice)
        }
        "voice_transcribe_upload" => {
            let a: VoiceTranscribeUpload = parse(args)?;
            let path = staging::path_in(&staging_dir(e, &caller)?, &a.upload)?;
            e.models().set_proxy(stored_proxy(db)).await;
            let progress = e.progress();
            let heard = crate::dictation::transcribe_clip(
                e.speech_to_text(),
                &crate::stt::SpeechHost {
                    transcriber: &e.media_host().transcriber,
                    models: e.models(),
                    progress: &*progress,
                },
                &stored_overrides(db),
                &path,
                crate::stt::Wants {
                    model: a.model,
                    language: a.language,
                    mic: crate::stt::Mic::Browser,
                },
            )
            .await;
            let _ = std::fs::remove_file(&path);
            to_json(heard?)
        }
        "pocket_tts_status" => {
            let models_dir = e.models().models_dir();
            to_json(crate::pocket_tts::status(models_dir, &voices_root()?))
        }
        "pocket_tts_download" => {
            let a: PocketDownload = parse(args)?;
            e.models().set_proxy(stored_proxy(db)).await;
            let progress = e.progress();
            crate::pocket_tts::download(e.models(), &*progress, &voices_root()?, &a.voice)
                .await
                .and_then(to_json)
        }
        "pocket_tts_voice_copy" => {
            let a: VoiceId = parse(args)?;
            e.models().set_proxy(stored_proxy(db)).await;
            let (progress, sidecars) = (e.progress(), e.media_host().sidecars);
            crate::pocket_tts::copy_voice(e.models(), &*progress, &sidecars, &voices_root()?, &a.id)
                .await
                .map(|()| Value::Null)
        }
        "notebook_links_check" => {
            let a: LinksCheck = parse(args)?;
            let proxy = stored_proxy(db);
            crate::notebook_links::check(&user()?, &a.notebook_id, a.urls, proxy.as_ref())
                .await
                .and_then(to_json)
        }
        "notebook_backup_stage" => {
            let (id, path) = staging::reserve_in(&staging_dir(e, &caller)?, "backup.zip");
            let counts = crate::notebook_files::backup::create_in(
                &user()?,
                crate::notebook_files::dir(&user_dir()?)?,
                path.to_string_lossy().into_owned(),
            )
            .await?;
            Ok(json!({ "id": id, "counts": counts }))
        }
        "notebook_backup_inspect_upload" => {
            let a: Upload = parse(args)?;
            let path = staging::path_in(&staging_dir(e, &caller)?, &a.upload)?;
            crate::notebook_files::backup::inspect(&user()?, path.to_string_lossy().into_owned())
                .await
                .and_then(to_json)
        }
        "notebook_backup_restore_upload" => {
            let a: RestoreUpload = parse(args)?;
            let path = staging::path_in(&staging_dir(e, &caller)?, &a.upload)?;
            let data = user_dir()?;
            let result = crate::notebook_files::backup::restore_in(
                &user()?,
                crate::notebook_files::dir(&data)?,
                &data,
                path.to_string_lossy().into_owned(),
                a.mode,
            )
            .await?;
            let _ = std::fs::remove_file(&path);
            to_json(result)
        }
        "get_diagnostics" => {
            let crash =
                crate::server::crash_telemetry::read(e.llama_host().crash_log_dir().as_deref());
            let d = crate::feedback::diagnostics(
                env!("CARGO_PKG_VERSION"),
                e.llama(),
                e.image_engine(),
                e.speech_to_text().logs(&e.media_host().transcriber).await,
                e.media_host().koko.get_logs().await,
                e.web(),
                db,
                &crash,
            )
            .await;
            to_json(d)
        }
        "get_search_stats" => to_json(crate::proxy::search_stats(e.web())?),
        "reset_lifetime_search_stats" => {
            e.web().sink.reset_lifetime()?;
            Ok(Value::Null)
        }
        "get_app_logs" => to_json(crate::app_log::get_app_logs()),
        "clear_app_logs" => {
            crate::app_log::clear_app_logs();
            Ok(Value::Null)
        }
        "clear_server_logs" => {
            e.llama().clear_logs().await;
            Ok(Value::Null)
        }
        "get_tts_logs" => to_json(e.media_host().koko.get_logs().await),
        "clear_tts_logs" => {
            e.media_host().koko.clear_logs().await;
            Ok(Value::Null)
        }
        "speech_to_text_logs" => {
            to_json(e.speech_to_text().logs(&e.media_host().transcriber).await)
        }
        "speech_to_text_clear_logs" => {
            let transcriber = e.media_host().transcriber;
            e.speech_to_text().clear_logs(&transcriber).await;
            Ok(Value::Null)
        }
        "whisper_video_logs" => to_json(e.media_host().transcriber.whisper.0.get_logs().await),
        "whisper_video_clear_logs" => {
            e.media_host().transcriber.whisper.0.clear_logs().await;
            Ok(Value::Null)
        }
        "image_engine_clear_logs" => {
            e.image_engine().clear_logs().await;
            Ok(Value::Null)
        }
        "comfy_logs" => to_json(crate::comfy::comfy_logs().await),
        "comfy_clear_logs" => {
            crate::comfy::comfy_clear_logs().await;
            Ok(Value::Null)
        }
        "get_llama_crash_log" => to_json(crate::server::crash_telemetry::read(
            e.llama_host().crash_log_dir().as_deref(),
        )),
        "clear_llama_crash_log" => {
            crate::server::crash_telemetry::clear(e.llama_host().crash_log_dir().as_deref());
            Ok(Value::Null)
        }
        "mcp_clear_server_logs" => {
            let a: McpLogs = parse(args)?;
            e.mcp().clear_logs(&a.id).await;
            Ok(Value::Null)
        }
        "mcp_server_logs" => {
            let a: McpLogs = parse(args)?;
            to_json(e.mcp().logs(&a.id).await)
        }
        "mcp_catalog" => to_json(crate::mcp::catalog::load()?.entries),
        "mcp_runtimes_available" => to_json(crate::runtimes::runtimes_available_in(
            e.resource_dir().as_deref(),
        )),
        "mcp_installed_manifests" => to_json(mcp_rpc::installed_manifests(db, &mcp_root(e)?)?),
        "mcp_update_status" => to_json(mcp_rpc::update_status(db, &mcp_root(e)?)?),
        "mcp_server_status" => {
            let a: McpLogs = parse(args)?;
            let status = e.mcp().status(&a.id).await;
            to_json(match reads_deploy_server(&a.id, &caller, db) {
                true => mcp_rpc::status_for_user(status),
                false => status,
            })
        }
        "mcp_connection_info" => {
            let a: McpLogs = parse(args)?;
            if reads_deploy_server(&a.id, &caller, db) {
                return Ok(Value::Null);
            }
            to_json(mcp_rpc::connection_info(e.mcp(), &a.id).await)
        }
        "mcp_list_tools" => {
            let a: McpLogs = parse(args)?;
            let file = own_caller(&caller).map(|_| own_file()).transpose()?;
            let owner = own_caller(&caller).zip(file.as_ref());
            let tools = mcp_rpc::list_tools(db, e.mcp(), &e.mcp_bridge(), &a.id, owner).await;
            to_json(match reads_deploy_server(&a.id, &caller, db) {
                true => mcp_rpc::tools_for_user(tools)?,
                false => tools?,
            })
        }
        "mcp_install_server" => {
            let a: McpInstall = parse(args)?;
            let install = mcp_rpc::install_env(
                mcp_root(e)?,
                crate::runtimes::NpmPlaces {
                    resource_dir: e.resource_dir(),
                    local_data_dir: e.local_data_dir().ok(),
                },
                e.events(),
            );
            mcp_rpc::install_server(e.mcp_installer(), &install, db, &a.entry_id, &a.server_id)
                .await?;
            Ok(Value::Null)
        }
        "mcp_cancel_install" => {
            e.mcp_installer().cancel().await;
            Ok(Value::Null)
        }
        "mcp_uninstall_server" => {
            let a: McpServerId = parse(args)?;
            mcp_rpc::uninstall_server(&mcp_root(e)?, &a.server_id).await?;
            Ok(Value::Null)
        }
        "mcp_start_server" => {
            let a: McpLogs = parse(args)?;
            match own_caller(&caller) {
                Some(user) => {
                    // One brought from another server may share another's id.
                    if mcp_rpc::ids_taken(db, e.scopes(), user).contains(&a.id) {
                        return Err(format!(
                            "Another MCP server here is called '{}': add yours again under \
                             another name.",
                            a.id
                        ));
                    }
                    mcp_rpc::start_own_server(
                        db,
                        e.mcp(),
                        &e.mcp_bridge(),
                        user,
                        &own_file()?,
                        &a.id,
                    )
                    .await?
                }
                None => mcp_rpc::start_server(db, &mcp_root(e)?, e.mcp(), &a.id).await?,
            }
            Ok(Value::Null)
        }
        "mcp_remote_sign_in_start" => {
            let a: McpBrowserSignIn = parse(args)?;
            let file = own_caller(&caller).map(|_| own_file()).transpose()?;
            let own = own_caller(&caller).zip(file.as_ref());
            to_json(mcp_rpc::sign_in_start(db, own, &a.id, &a.origin).await?)
        }
        // Server ids are unique across the server, so a sign-in waiting for
        // one is that server's owner's.
        // A server sharing a sign-in group waits under the group's key.
        "mcp_remote_sign_in_wait" => {
            let a: McpLogs = parse(args)?;
            not_their_sign_in(&caller, db, own_file, &a.id)?;
            let file = own_caller(&caller).map(|_| own_file()).transpose()?;
            let own = own_caller(&caller).zip(file.as_ref());
            let key = mcp_rpc::sign_in_key(db, own, &a.id)?;
            crate::mcp::oauth::wait_from_browser(&key).await?;
            Ok(Value::Null)
        }
        "mcp_remote_sign_in_cancel" => {
            let a: McpLogs = parse(args)?;
            not_their_sign_in(&caller, db, own_file, &a.id)?;
            let file = own_caller(&caller).map(|_| own_file()).transpose()?;
            let own = own_caller(&caller).zip(file.as_ref());
            let key = mcp_rpc::sign_in_key(db, own, &a.id)?;
            crate::mcp::oauth::cancel(&key);
            Ok(Value::Null)
        }
        "mcp_remote_sign_out" => {
            let a: McpLogs = parse(args)?;
            let file = own_caller(&caller).map(|_| own_file()).transpose()?;
            let own = own_caller(&caller).zip(file.as_ref());
            to_json(mcp_rpc::sign_out(db, e.mcp(), own, &a.id).await?)
        }
        "oauth_sign_in_paste" => {
            let a: OAuthPaste = parse(args)?;
            crate::oauth_redirect::deliver_url(&a.url)?;
            Ok(Value::Null)
        }
        "secret_available" => to_json(crate::secrets::available().await),
        "secret_store_kind" => to_json(crate::secrets::store_kind().await),
        "secret_set" => {
            let a: SecretValue = parse(args)?;
            let key = match own_caller(&caller).and_then(|u| own_server_key(u, &a.key)) {
                Some(key) => key?,
                None => crate::secrets::key_for_caller(who, caller.admin, &a.key)?,
            };
            crate::secrets::set(&key, &a.value).await?;
            Ok(Value::Null)
        }
        "secret_delete" => {
            let a: SecretKey = parse(args)?;
            let key = match own_caller(&caller).and_then(|u| own_server_key(u, &a.key)) {
                Some(key) => key?,
                None => crate::secrets::key_for_caller(who, caller.admin, &a.key)?,
            };
            crate::secrets::delete(&key).await?;
            Ok(Value::Null)
        }
        "mcp_run_setup_command" => {
            let a: McpSetupStep = parse(args)?;
            to_json(mcp_rpc::run_setup_step(db, &mcp_root(e)?, &a.server_id, a.step).await?)
        }
        "app_toolchest_probe" => {
            #[derive(Deserialize)]
            struct At {
                url: String,
            }
            let a: At = parse(args)?;
            to_json(crate::app_toolchest::detect::probe_for(db, &a.url).await?)
        }
        "app_toolchest_status" => {
            let a: McpLogs = parse(args)?;
            to_json(match own_caller(&caller) {
                Some(_) => access::status(&deploy(e, &caller)?).await?,
                None => status_of_saved(db, e.mcp(), &a.id).await?,
            })
        }
        "mcp_servers_save" => {
            let a: McpServers = parse(args)?;
            match own_caller(&caller) {
                Some(user) => {
                    let taken = mcp_rpc::ids_taken(db, e.scopes(), user);
                    let gone =
                        mcp_rpc::save_own_servers(db, &own_file()?, user, &taken, a.servers)?;
                    mcp_rpc::forget_own_servers(db, e.mcp(), &e.mcp_bridge(), &gone).await;
                }
                None => mcp_rpc::save_servers(db, a.servers)?,
            }
            // A shared one shows to everyone, a user's own only to them.
            e.events()
                .for_user(own_caller(&caller))
                .publish(CoreEvent::settings_changed_by_page(
                    SettingsSection::Integrations,
                    a.by,
                ));
            Ok(Value::Null)
        }
        "mcp_stop_server" => {
            let a: McpLogs = parse(args)?;
            if own_caller(&caller).is_some()
                && !haruspex_core::tools::mcp::access::is_own_server(db, &own_file()?, &a.id)
            {
                return Err("Only an admin can stop a server everyone shares.".into());
            }
            mcp_rpc::stop_server(e.mcp(), &e.mcp_bridge(), &a.id).await?;
            Ok(Value::Null)
        }
        // The browser's own lines, made fit for a public issue. Secrets kept
        // inline in its settings aren't taken from it: a browser has none.
        "feedback_redact" => {
            let a: Lines = parse(args)?;
            to_json(crate::feedback::feedback_redact(a.lines, None))
        }
        "memory_model_present" => {
            to_json(crate::memory::commands::memory_model_present(embed_dir(e)?).await?)
        }
        "memory_count" => to_json(crate::memory::commands::memory_count(&user()?).await?),
        "memory_list" => {
            let a: MemoryPage = parse(args)?;
            let page =
                crate::memory::commands::memory_list(&user()?, a.offset, a.limit, a.filter).await?;
            to_json(page)
        }
        "memory_similar_pairs" => {
            let a: MemoryPairs = parse(args)?;
            let pairs =
                crate::memory::commands::memory_similar_pairs(&user()?, a.min_similarity, a.limit)
                    .await?;
            to_json(pairs)
        }
        "memory_download_model" => {
            crate::memory::commands::memory_download_model(embed_dir(e)?).await?;
            Ok(Value::Null)
        }
        "memory_unload_model" => {
            crate::memory::commands::memory_unload_model().await?;
            Ok(Value::Null)
        }
        "memory_extract_now" => {
            let a: LeftChat = parse(args)?;
            crate::memory::commands::memory_extract_now(
                e.chat_turns(),
                caller.user_id.as_deref(),
                a.conversation_id,
            )
            .await?;
            Ok(Value::Null)
        }
        "memory_extract_cancel" => {
            crate::memory::commands::memory_extract_cancel(
                e.chat_turns(),
                caller.user_id.as_deref(),
            )
            .await?;
            Ok(Value::Null)
        }
        "memory_update" => {
            let a: MemoryEdit = parse(args)?;
            let changed =
                crate::memory::commands::memory_update(embed_dir(e)?, &user()?, a.id, a.content)
                    .await?;
            to_json(changed)
        }
        "memory_delete" => {
            let a: VoiceId = parse(args)?;
            to_json(crate::memory::commands::memory_delete(&user()?, a.id).await?)
        }
        "memory_delete_all" => to_json(crate::memory::commands::memory_delete_all(&user()?).await?),
        "memory_merge" => {
            let a: MemoryMerge = parse(args)?;
            crate::memory::commands::memory_merge(
                embed_dir(e)?,
                &user()?,
                a.keep_id,
                a.delete_ids,
                a.content,
            )
            .await?;
            Ok(Value::Null)
        }
        "notebook_semantic_status" => {
            to_json(crate::notebook_files::semantic_status(&user()?, embed_dir(e)?).await?)
        }
        "notebook_embed_pending" => {
            let a: EmbedPending = parse(args)?;
            to_json(crate::notebook_files::embed_pending(&user()?, embed_dir(e)?, a.limit).await?)
        }
        "agent_feedback_list" => to_json(
            crate::agent_feedback::list(crate::agent_feedback::feedback_dir_in(&e.data_dir()?))
                .await?,
        ),
        "agent_feedback_clear" => {
            crate::agent_feedback::clear(crate::agent_feedback::feedback_dir_in(&e.data_dir()?))
                .await?;
            Ok(Value::Null)
        }
        // The redacted zip, written straight into staging, where the browser
        // can download it, rather than into this computer's Downloads.
        "agent_feedback_export_stage" => {
            let a: FeedbackExport = parse(args)?;
            let staged = staging_dir(e, &caller)?;
            let saved = crate::agent_feedback::export(staged.clone(), a.summary, a.reports).await?;
            let from = PathBuf::from(&saved.path);
            let name = from
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "haruspex-model-feedback.zip".to_string());
            let (id, to) = staging::reserve_in(&staged, &name);
            std::fs::rename(&from, &to)
                .or_else(|_| std::fs::copy(&from, &to).map(|_| ()))
                .map_err(|e| format!("Can't stage the reports: {e}"))?;
            let _ = std::fs::remove_file(&from);
            Ok(json!({ "id": id, "name": name, "count": saved.count }))
        }
        "list_audio_input_devices" => to_json(e.audio_input_devices()?),
        "list_audio_output_devices" => to_json(e.audio_output_devices()?),
        "audio_cache_size" => to_json(crate::audio_cache::store::audio_cache_size(&user()?).await?),
        "audio_cache_clear" => {
            crate::audio_cache::clear_unlinked(
                &user()?,
                &crate::audio_cache::cache_dir_in(&user_dir()?)?,
            )?;
            Ok(Value::Null)
        }
        "whisper_video_model_path" => to_json(crate::models::whisper_video_model_path(e.models())),
        "video_binaries_status" => {
            to_json(crate::video::ops::video_binaries_status(stored_overrides(db)).await)
        }
        "video_encoders_test" => to_json(
            crate::video::ops::encoders_test(stored_overrides(db), e.cache_dir().ok()).await?,
        ),
        "media_shims_set" => {
            let a: Shims = parse(args)?;
            let dir = e.local_data_dir()?;
            let set = tokio::task::spawn_blocking(move || {
                crate::media_env::set_shims_in(&dir, a.enabled)
            })
            .await
            .map_err(|e| e.to_string())??;
            to_json(set)
        }
        "probe_inference_server" | "server_models_list" | "speech_server_models" => {
            let a: ServerProbe = parse(args)?;
            let key = resolve_key(db, &a.base_url, a.api_key).await?;
            match cmd {
                "probe_inference_server" => {
                    to_json(crate::inference::probe_inference_server(a.base_url, key).await?)
                }
                "server_models_list" => {
                    to_json(crate::rerank::server_models_list(a.base_url, key).await?)
                }
                _ => to_json(crate::speech_server::speech_server_models(a.base_url, key).await?),
            }
        }
        "toolchest_json" | "lemonade_json" | "ace_json" | "comfy_json" => {
            let ServerCall { mut call } = parse(args)?;
            call.api_key = resolve_key(db, &call.base_url, Some(call.api_key.clone()))
                .await?
                .unwrap_or_default();
            let answer = match cmd {
                "toolchest_json" => crate::toolchest::toolchest_json(call).await,
                "lemonade_json" => crate::lemonade::lemonade_json(call).await,
                "ace_json" => crate::ace::ace_json(call).await,
                _ => crate::comfy::comfy_json(call).await,
            };
            answer.map_err(comfy_err)
        }
        "lemonade_catalogue" => to_json(crate::lemonade::lemonade_catalogue()),
        "comfy_cancel" => {
            let a: CallId = parse(args)?;
            crate::comfy::comfy_cancel(a.id);
            Ok(Value::Null)
        }
        "conversation_memory_cursor" => {
            let a: ConversationMemory = parse(args)?;
            to_json(
                crate::memory::commands::conversation_memory_cursor(&user()?, a.conversation_id)
                    .await?,
            )
        }
        "conversation_set_memory_enabled" => {
            let a: ConversationMemory = parse(args)?;
            crate::memory::commands::conversation_set_memory_enabled(
                &user()?,
                a.conversation_id,
                a.enabled,
            )
            .await?;
            Ok(Value::Null)
        }
        _ => Err(format!("Unknown RPC command: {cmd}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preview_is_of_the_callers_own_session_folder() {
        let site = tempfile::tempdir().unwrap();
        std::fs::write(site.path().join("index.html"), "x").unwrap();
        let user = UserDb::open_in_memory();
        let id = user
            .create_code_session(&site.path().to_string_lossy(), None, None)
            .unwrap()
            .id;
        let preview = crate::preview::PreviewServer::default();
        let args = |session_id: &str, path: &str| PreviewServeArgs {
            session_id: session_id.into(),
            path: path.into(),
        };
        let url = preview_serve(&preview, &user, Some("u1"), &args(&id, "index.html")).unwrap();
        let url = url["url"].as_str().unwrap();
        assert!(
            url.starts_with("/preview/") && url.ends_with("/index.html"),
            "{url}"
        );
        // The same address the turn's `show_preview` gives it.
        let served = preview
            .map(
                &crate::preview::user_session_key(Some("u1"), &id),
                &site.path().to_string_lossy(),
                "index.html",
            )
            .unwrap();
        assert_eq!(served.web_path(), url);

        assert!(preview_serve(&preview, &user, Some("u1"), &args("nope", "index.html")).is_err());
        let outside = preview_serve(&preview, &user, Some("u1"), &args(&id, "../x.html"));
        assert!(outside.unwrap_err().starts_with("Not inside"));
        assert!(COMMANDS.contains(&("preview_serve", HostRpcAccess::Drive)));
    }

    #[test]
    fn a_checkout_is_looked_for_only_in_the_callers_own_folders() {
        let base = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let clone = |name: &str| {
            let dir = base.path().join(name).join("repo");
            std::fs::create_dir_all(dir.join(".git")).unwrap();
            let config = "[remote \"origin\"]\n\turl = https://github.com/o/r.git\n";
            std::fs::write(dir.join(".git/config"), config).unwrap();
            dir.to_string_lossy().into_owned()
        };
        let (anns, bobs) = (clone("ann"), clone("bob"));
        let find = |roots: &[&String], held: Option<&[PathBuf]>| {
            let a = CheckoutFind {
                repo: "o/r".into(),
                roots: roots.iter().map(|r| r.to_string()).collect(),
            };
            checkout_among(a, data.path(), held)
        };
        let bob = [base.path().join("bob")];
        assert_eq!(find(&[&anns, &bobs], Some(&bob)), Some(bobs.clone()));
        assert_eq!(find(&[&anns], Some(&bob)), None);
        // An admin, and the desktop.
        assert_eq!(find(&[&anns, &bobs], None), Some(anns.clone()));
    }

    #[test]
    fn a_page_reaches_a_jobs_files_only_through_a_checked_folder() {
        for (cmd, access) in project_files::COMMANDS {
            assert_eq!(*access, HostRpcAccess::Drive, "{cmd}");
            let folder = project_files::folder_arg(cmd);
            assert!(matches!(folder, Some(FolderArg::At("workdir"))), "{cmd}");
            assert!(!COMMANDS.iter().any(|(c, _)| c == cmd), "{cmd}");
        }
        // Opening folders to the sandbox is an administrator's to do.
        let grant = ("command_sandbox_grant_toolchains", HostRpcAccess::Admin);
        assert!(COMMANDS.contains(&grant));
    }

    /// Any program that answers `--version` like Chromium will do.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_search_browser_is_the_one_in_settings() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("chromium");
        std::fs::write(&program, "#!/bin/sh\necho Chromium 1.2.3\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let db = InstanceDb::open_in_memory();
        haruspex_core::settings::put_section_value(
            &db,
            haruspex_core::settings::SettingsSection::Integrations,
            &json!({ "browserPath": program.to_string_lossy() }),
        )
        .unwrap();
        assert_eq!(
            search_browser_version(&db).await.as_deref(),
            Some("Chromium 1.2.3")
        );
        assert!(COMMANDS.contains(&("search_browser_version", HostRpcAccess::Read)));
    }

    #[test]
    fn a_new_projects_folder_is_checked_by_core() {
        assert!(COMMANDS.contains(&("code_project_create", HostRpcAccess::Drive)));
        let new_in = |parent| {
            Some(FolderArg::NewIn {
                parent,
                name: "name",
            })
        };
        assert_eq!(folder_arg("code_project_create"), new_in("parent"));
        assert_eq!(folder_arg("deploy_provision_start"), new_in("folder"));
        // Only a command that makes a folder is let into the home folder.
        assert_eq!(folder_arg("deploy_adopt"), Some(FolderArg::At("folder")));
        assert_eq!(folder_arg("preview_serve"), None);
        let mut caller = HostRpcCaller::default();
        assert!(checked_folder(&caller).is_err());
        caller.folder = Some("/srv/haruspex/ann".into());
        assert_eq!(checked_folder(&caller).unwrap(), "/srv/haruspex/ann");
    }

    #[test]
    fn a_rewind_is_of_the_callers_own_session() {
        let site = tempfile::tempdir().unwrap();
        let folder = site.path().to_string_lossy().into_owned();
        let user = UserDb::open_in_memory();
        let id = user.create_code_session(&folder, None, None).unwrap().id;
        let file = site.path().join("a.txt");
        std::fs::write(&file, "before").unwrap();
        checkpoints::save_before(&user, &id, 0, &folder, &["a.txt".into()]);
        std::fs::write(&file, "after").unwrap();
        checkpoints::record_after(&user, &id, 0, &folder, &["a.txt".into()]);

        let plan = |db: &UserDb| {
            let args = json!({ "sessionId": id, "at": 0, "workdir": "/elsewhere" });
            checkpoint_plan(db, &parse(args).unwrap())
        };
        assert_eq!(plan(&user).unwrap()[0]["status"], "ready");
        let rewind = |db: &UserDb| {
            let args = json!({ "sessionId": id, "at": 0, "restore": true, "overwrite": [] });
            checkpoint_rewind(db, &parse(args).unwrap())
        };
        let other = UserDb::open_in_memory();
        assert!(plan(&other).is_err());
        assert!(rewind(&other).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "after");
        assert_eq!(rewind(&user).unwrap()["restored"], json!(["a.txt"]));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "before");
    }

    #[tokio::test]
    async fn a_background_command_is_of_the_callers_own_session() {
        let site = tempfile::tempdir().unwrap();
        let folder = site.path().to_string_lossy().into_owned();
        let user = UserDb::open_in_memory();
        let id = user.create_code_session(&folder, None, None).unwrap().id;
        let logs = tempfile::tempdir().unwrap();
        let bg = CodeBgManager::new(logs.path().into(), None);
        let started = bg
            .start(id.clone(), folder, None, "echo hello".into(), None)
            .await
            .unwrap();

        let mine = own_processes(&user, bg.status(Some(&id)));
        assert_eq!(mine.len(), 1);
        assert_eq!(own_process(&bg, &user, &started.id).unwrap().owner, id);
        let other = UserDb::open_in_memory();
        assert!(own_processes(&other, bg.status(Some(&id))).is_empty());
        assert!(own_process(&bg, &other, &started.id).is_err());
        bg.stop_owner(&id).await;
    }

    #[tokio::test]
    async fn a_file_is_read_from_the_callers_own_session_folder() {
        let parent = tempfile::tempdir().unwrap();
        let folder = parent.path().join("project");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(folder.join("long.txt"), "é".repeat(MAX_FILE_CHARS + 1)).unwrap();
        std::fs::write(parent.path().join("secret.txt"), "no").unwrap();
        let user = UserDb::open_in_memory();
        let id = user
            .create_code_session(&folder.to_string_lossy(), None, None)
            .unwrap()
            .id;
        let read = |db: &UserDb, path: &str| {
            session_file(
                db.clone(),
                SessionFileArgs {
                    session_id: id.clone(),
                    path: path.into(),
                },
            )
        };
        assert_eq!(
            read(&user, "a.txt").await.unwrap(),
            json!({ "path": "a.txt", "content": "one\ntwo\n", "truncated": false })
        );
        let long = read(&user, "long.txt").await.unwrap();
        assert_eq!(long["truncated"], true);
        assert_eq!(
            long["content"].as_str().unwrap().chars().count(),
            MAX_FILE_CHARS
        );
        assert!(read(&user, "../secret.txt").await.is_err());
        assert!(read(&UserDb::open_in_memory(), "a.txt").await.is_err());
    }

    #[test]
    fn only_an_admin_changes_the_servers_mcp_servers() {
        let user = |admin| HostRpcCaller {
            user_id: Some("0b9e1c1e-3a52-4f43-9d4c-6a1f2c5d7e80".into()),
            admin,
            ..Default::default()
        };
        for cmd in INSTANCE_CHANGES {
            assert!(COMMANDS.iter().any(|(c, _)| c == cmd), "{cmd}");
            // Their own servers' changes are checked by the handler.
            let own = OWN_SERVER_CHANGES.contains(cmd);
            assert_eq!(refused(cmd, &user(false)).is_none(), own, "{cmd}");
            assert!(refused(cmd, &user(true)).is_none(), "{cmd}");
            // The desktop, and a server with no users.
            assert!(refused(cmd, &HostRpcCaller::default()).is_none(), "{cmd}");
        }
        assert!(refused("mcp_server_status", &user(false)).is_none());
    }

    /// Someone who isn't an admin reads only a shared server's log, status
    /// and tools, and their own; an admin, the desktop and a server with no
    /// users read any.
    #[test]
    fn a_user_reads_only_a_shared_servers_log_and_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let db = InstanceDb::open(&dir.path().join("i.db")).unwrap();
        let bob = db.create_user("bob", "h", false, 0).unwrap().id;
        haruspex_core::settings::put_section_value(
            &db,
            haruspex_core::settings::SettingsSection::Integrations,
            &serde_json::json!({ "integrations": { "mcp": { "servers": [
                { "id": "mine", "enabled": true },
                { "id": "ours", "enabled": true, "shared": true }
            ] } } }),
        )
        .unwrap();
        let file = UserDb::open_in_memory();
        haruspex_core::tools::mcp::access::put_own_servers(
            &db,
            &file,
            vec![serde_json::json!({ "id": "bobs", "enabled": true })],
        )
        .unwrap();
        let bob = HostRpcCaller {
            user_id: Some(bob),
            admin: false,
            ..Default::default()
        };
        let args = |id: &str| serde_json::json!({ "id": id });
        for cmd in SERVER_READS {
            assert!(COMMANDS.iter().any(|(c, _)| c == cmd), "{cmd}");
            let hidden = |id: &str| hidden_server(cmd, &args(id), &bob, &db, &file).is_some();
            assert!(hidden("mine"), "{cmd}");
            assert!(!hidden("ours"), "{cmd}");
            assert!(!hidden("bobs"), "{cmd}");
            assert!(hidden_server(cmd, &serde_json::json!({}), &bob, &db, &file).is_some());
            let admin = HostRpcCaller {
                admin: true,
                ..bob.clone()
            };
            assert!(hidden_server(cmd, &args("mine"), &admin, &db, &file).is_none());
        }
        assert!(hidden_server("mcp_catalog", &args("mine"), &bob, &db, &file).is_none());
    }

    /// Someone who may only deploy reads whether App Toolchest runs and the
    /// tools they may use: not its log, where it is, or why it failed.
    #[test]
    fn a_user_who_may_deploy_reads_little_of_app_toolchest() {
        let dir = tempfile::tempdir().unwrap();
        let db = InstanceDb::open(&dir.path().join("i.db")).unwrap();
        db.create_user("ann", "h", true, 0).unwrap();
        let id = db.create_user("bob", "h", false, 0).unwrap().id;
        let at = serde_json::json!({ "id": "at", "enabled": true, "source": {
            "kind": "remote", "url": "https://apps.example.test/mcp", "entryId": "app-toolchest"
        } });
        haruspex_core::settings::put_section_value(
            &db,
            haruspex_core::settings::SettingsSection::Integrations,
            &serde_json::json!({ "integrations": { "mcp": { "servers": [at] } } }),
        )
        .unwrap();
        let file = UserDb::open_in_memory();
        let bob = HostRpcCaller {
            user_id: Some(id.clone()),
            admin: false,
            ..Default::default()
        };
        let args = serde_json::json!({ "id": "at" });
        let hidden = |cmd: &str| hidden_server(cmd, &args, &bob, &db, &file);
        for cmd in SERVER_READS {
            assert!(hidden(cmd).is_some(), "{cmd}");
        }
        let patch = haruspex_core::db::UserPatch {
            may_deploy: Some(true),
            ..Default::default()
        };
        db.update_user(&id, &patch).unwrap();
        for cmd in SERVER_READS {
            assert_eq!(hidden(cmd).is_some(), *cmd == "mcp_server_logs", "{cmd}");
        }
        assert!(reads_deploy_server("at", &bob, &db));
        assert!(!reads_deploy_server("other", &bob, &db));
        let admin = HostRpcCaller {
            admin: true,
            ..bob.clone()
        };
        assert!(!reads_deploy_server("at", &admin, &db));
        assert!(!reads_deploy_server("at", &HostRpcCaller::default(), &db));

        use crate::sidecar_util::SidecarStatus;
        let failed = SidecarStatus::Error("https://apps.example.test refused".into());
        let shown = to_json(mcp_rpc::status_for_user(failed)).unwrap();
        assert_eq!(shown["type"], "Error");
        assert!(!shown.to_string().contains("example"));
        assert_eq!(
            mcp_rpc::status_for_user(SidecarStatus::Ready),
            SidecarStatus::Ready
        );
        let tool = |name: &str| crate::mcp::types::McpToolDescriptor {
            name: name.into(),
            title: None,
            description: None,
            input_schema: serde_json::json!({}),
            annotations: None,
        };
        let all = Ok(vec![tool("app_exec"), tool("app_logs"), tool("brand_new")]);
        let shown = mcp_rpc::tools_for_user(all).unwrap();
        let shown: Vec<&str> = shown.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(shown, ["app_logs"]);
        let failed = mcp_rpc::tools_for_user(Err("https://apps.example.test refused".into()));
        assert!(!failed.unwrap_err().contains("example"));
    }

    /// Someone who isn't an admin signs in to and out of their own servers
    /// only: a sign-in waiting for a shared server is an admin's.
    #[test]
    fn a_user_signs_in_only_to_their_own_servers() {
        let dir = tempfile::tempdir().unwrap();
        let db = InstanceDb::open(&dir.path().join("i.db")).unwrap();
        let bob = db.create_user("bob", "h", false, 0).unwrap().id;
        let file = || -> Result<UserDb, String> {
            let file = UserDb::open_in_memory();
            haruspex_core::tools::mcp::access::put_own_servers(
                &db,
                &file,
                vec![serde_json::json!({ "id": "bobs", "enabled": true })],
            )?;
            Ok(file)
        };
        let bob = HostRpcCaller {
            user_id: Some(bob),
            admin: false,
            ..Default::default()
        };
        assert!(not_their_sign_in(&bob, &db, file, "bobs").is_ok());
        assert!(not_their_sign_in(&bob, &db, file, "ours").is_err());
        let admin = HostRpcCaller {
            admin: true,
            ..bob.clone()
        };
        assert!(not_their_sign_in(&admin, &db, file, "ours").is_ok());
        for cmd in OWN_SERVER_CHANGES {
            assert!(INSTANCE_CHANGES.contains(cmd), "{cmd}");
            assert!(refused(cmd, &bob).is_none(), "{cmd}");
        }
    }

    /// A token someone who isn't an admin keeps for a server is under their
    /// own prefix, whatever server id they name; any other MCP secret is
    /// the instance's, and theirs to change only as an admin.
    #[test]
    fn a_users_server_token_is_kept_under_their_prefix() {
        let bob = "0b9e1c1e-3a52-4f43-9d4c-6a1f2c5d7e80";
        assert_eq!(
            own_server_key(bob, "mcp:s1:remoteToken").unwrap().unwrap(),
            format!("u:{bob}:mcp:s1:remoteToken")
        );
        assert!(own_server_key(bob, "mcp:s1:oauth").unwrap().is_err());
        assert!(own_server_key(bob, "mcp:../x:remoteToken")
            .unwrap()
            .is_err());
        assert!(own_server_key(bob, "apikey:k1").is_none());
        assert!(own_server_key("not-a-user", "mcp:s1:remoteToken")
            .unwrap()
            .is_err());
    }

    #[test]
    fn only_a_key_settings_pairs_with_openrouter_is_sent_there() {
        use haruspex_core::settings::{put_section_value, SettingsSection};
        let db = InstanceDb::open_in_memory();
        put_section_value(
            &db,
            SettingsSection::Media,
            &json!({ "imageModels": [
                { "id": "a", "backend": "openrouter", "keyId": "k-image", "url": "" },
                { "id": "b", "backend": "llama-toolchest", "keyId": "k-toolchest", "url": "http://box:3000" }
            ] }),
        )
        .unwrap();
        put_section_value(
            &db,
            SettingsSection::Inference,
            &json!({ "savedServers": [
                { "url": "https://openrouter.ai/api", "keyId": "k-inference" }
            ] }),
        )
        .unwrap();
        assert!(openrouter_key_saved(&db, "k-image").unwrap());
        assert!(openrouter_key_saved(&db, "k-inference").unwrap());
        assert!(!openrouter_key_saved(&db, "k-toolchest").unwrap());
        assert!(!openrouter_key_saved(&db, "k-brave").unwrap());
    }

    #[test]
    fn a_page_calls_only_its_own_tools_on_servers_it_may_use() {
        let servers = [
            json!({ "id": "gh", "enabled": true, "toolEnabled": { "issue_write": false },
                "source": { "kind": "remote", "entryId": "github-hosted" } }),
            json!({ "id": "cal", "enabled": true,
                "source": { "kind": "remote", "entryId": "google-calendar" } }),
            json!({ "id": "off", "enabled": false,
                "source": { "kind": "catalog", "entryId": "github" } }),
            json!({ "id": "files", "enabled": true,
                "source": { "kind": "catalog", "entryId": "filesystem" } }),
        ];
        let may = |id, tool, admin| may_call_tool(&servers, id, tool, admin).is_ok();
        assert!(may("gh", "list_issues", false));
        assert!(may("cal", "list_events", false));
        // Not a page's tool, another server's tool, off, or not theirs.
        assert!(!may("gh", "delete_file", true));
        assert!(!may("cal", "create_event", true));
        assert!(!may("files", "list_issues", true));
        assert!(!may("off", "list_issues", true));
        assert!(!may("someone-elses", "list_issues", false));
        // Turned off in Settings: an admin's own click still goes.
        assert!(!may("gh", "issue_write", false));
        assert!(may("gh", "issue_write", true));
    }

    #[test]
    fn everyones_logs_are_an_admins() {
        let ann = HostRpcCaller {
            user_id: Some("ann".into()),
            admin: true,
            ..Default::default()
        };
        let bob = HostRpcCaller {
            user_id: Some("bob".into()),
            ..Default::default()
        };
        // A server with no users, and the desktop.
        let nobody = HostRpcCaller::default();
        for cmd in LOG_READS.iter().chain(&["reset_lifetime_search_stats"]) {
            assert!(refused(cmd, &bob).is_some(), "{cmd}");
            assert!(refused(cmd, &ann).is_none(), "{cmd}");
            assert!(refused(cmd, &nobody).is_none(), "{cmd}");
        }
        assert!(refused("get_search_stats", &bob).is_none());
    }

    /// Logs opens in a browser too: a command it reads or clears with that
    /// isn't answered leaves its tab loading for ever.
    #[test]
    fn logs_works_in_a_browser() {
        let page = include_str!("../../../../../src/lib/components/LogViewer.svelte");
        let called = page.split("rpc.").skip(1).map(|rest| {
            rest.split(|c: char| !(c.is_ascii_lowercase() || c == '_'))
                .next()
                .unwrap()
        });
        let mut seen = 0;
        for cmd in called.filter(|c| c.contains('_') && *c != "feedback_redact") {
            assert!(COMMANDS.iter().any(|(c, _)| *c == cmd), "{cmd}");
            seen += 1;
        }
        assert!(seen > 15, "{seen}");
    }

    #[test]
    fn every_git_command_has_its_folder_checked() {
        for (cmd, _) in COMMANDS.iter().filter(|(c, _)| c.starts_with("code_git_")) {
            assert!(folder_arg(cmd).is_some(), "{cmd}");
        }
    }

    /// Who may run each is tested command by command
    /// (`app_toolchest::access_tests`).
    #[test]
    fn every_deploy_command_is_in_the_table_of_who_may_run_it() {
        let mut sent: Vec<&str> = COMMANDS.iter().map(|(c, _)| *c).collect();
        sent.retain(|c| c.starts_with("deploy_"));
        let mut table = crate::app_toolchest::access_tests::COMMANDS.to_vec();
        sent.sort_unstable();
        table.sort_unstable();
        assert_eq!(sent, table);
    }

    #[test]
    fn every_command_has_an_arm() {
        // The `_` arm answers "Unknown", so a listed command without its own
        // arm would fail every call. Each name appears in `call` as a match arm.
        let src = include_str!("host_rpc.rs");
        let body = src.split("async fn call(").nth(1).unwrap();
        for (cmd, _) in COMMANDS {
            // Settings → Integrations' commands have theirs in their module.
            if integrations_rpc::COMMANDS.contains(cmd) {
                continue;
            }
            assert!(body.contains(&format!("\"{cmd}\" =>")), "{cmd}");
        }
        for cmd in integrations_rpc::COMMANDS {
            assert!(COMMANDS.iter().any(|(c, _)| c == cmd), "{cmd} is listed");
        }
    }

    #[test]
    fn a_browser_drives_a_sessions_pr_badge_but_never_takes_auto_fixs_turn() {
        let names: Vec<&str> = COMMANDS.iter().map(|(c, _)| *c).collect();
        for cmd in [
            "code_pr_get",
            "code_pr_link",
            "code_pr_set_auto_fix",
            "code_pr_unlink",
        ] {
            assert!(names.contains(&cmd), "{cmd}");
        }
        // The window or the server's Auto-fix takes what it holds, once.
        assert!(!names.contains(&"code_pr_take_fix"));
        assert!(!names.contains(&"code_pr_fix_ended"));
    }

    #[test]
    fn a_browser_can_write_secrets_but_never_read_one() {
        let names: Vec<&str> = COMMANDS.iter().map(|(c, _)| *c).collect();
        assert!(names.contains(&"secret_set"));
        assert!(names.contains(&"secret_delete"));
        assert!(!names.iter().any(|c| c.starts_with("secret_get")));
        for (cmd, access) in COMMANDS {
            if *cmd == "secret_set" || *cmd == "secret_delete" {
                assert!(matches!(access, HostRpcAccess::Drive), "{cmd}");
            }
        }
    }

    #[test]
    fn no_command_takes_program_paths_from_the_browser() {
        // ffmpeg and melt paths are programs to run, and core refuses those
        // settings from a browser: every command uses the stored ones.
        let src = include_str!("host_rpc.rs");
        let args = src.split("const COMMANDS").next().unwrap();
        assert!(!args.contains("overrides: BinaryOverrides,"));
        assert!(!args.contains("Option<BinaryOverrides>"));
    }
}
