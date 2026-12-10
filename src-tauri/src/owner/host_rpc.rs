//! The desktop's own commands for a browser on `/api/v1/rpc/{cmd}`
//! (`haruspex_core::http_api::HostRpc`): saved voices, notebook backups,
//! diagnostics, Memory, semantic search, model feedback reports, audio
//! devices, the audio cache and the video tools, which live in this crate
//! rather than in core.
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

use haruspex_core::http_api::{HostRpc, HostRpcAccess, HostRpcFuture};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use super::staging;
use crate::db::{Database, RestoreMode};
use crate::video::binaries::BinaryOverrides;

/// How a browser names a stored API key in a call ([`resolve_key`]).
const KEY_REF: &str = "haruspex-key-ref:";

/// The key a call to `url` carries: a value the browser sent as it is, or for
/// a [`KEY_REF`] the stored key's value, refused unless Settings holds that
/// key for `url`.
async fn resolve_key(
    app: &AppHandle,
    url: &str,
    key: Option<String>,
) -> Result<Option<String>, String> {
    let Some(key) = key.filter(|k| !k.is_empty()) else {
        return Ok(None);
    };
    let Some(id) = key.strip_prefix(KEY_REF) else {
        return Ok(Some(key));
    };
    let db = app.state::<Database>();
    if !haruspex_core::settings::key_saved_for(&db, id, url)? {
        return Err(format!(
            "That API key isn't saved for {}. Pair them in Settings on the computer Haruspex runs on.",
            url.trim()
        ));
    }
    crate::host_tools::media::api_key(&db, id)
        .await
        .map(Some)
        .ok_or_else(|| "The API key has no value on the computer Haruspex runs on.".to_string())
}

/// Whether Settings pairs key `id` with OpenRouter: the OpenRouter server as
/// Settings → Inference saves it, or an image or video model on the
/// `openrouter` backend. Only then does a browser's reference to it reach
/// openrouter.ai, so a key saved for another service never goes there.
fn openrouter_key_saved(db: &Database, id: &str) -> Result<bool, String> {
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
async fn openrouter_key_status(app: &AppHandle, key: &str) -> Result<Value, String> {
    use crate::host_tools::media::image_openrouter::OPENROUTER_BASE;
    let key = match key.strip_prefix(KEY_REF) {
        Some(id) => {
            let db = app.state::<Database>();
            if !openrouter_key_saved(&db, id)? {
                return Err(
                    "That API key isn't saved for OpenRouter. Pair them in Settings on the computer Haruspex runs on."
                        .to_string(),
                );
            }
            crate::host_tools::media::api_key(&db, id)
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
        stored_proxy(app).as_ref(),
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
fn stored_overrides(app: &AppHandle) -> BinaryOverrides {
    crate::host_tools::media::job_media::video_overrides(&app.state::<Database>())
}

pub struct AppHostRpc(pub AppHandle);

fn parse<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| format!("Invalid RPC arguments: {e}"))
}

fn to_json<T: Serialize>(v: T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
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

#[derive(Deserialize)]
struct TaskOwned {
    owner: String,
}

const COMMANDS: &[(&str, HostRpcAccess)] = &[
    ("voices_list", HostRpcAccess::Read),
    ("voice_set_ref_text", HostRpcAccess::Drive),
    ("voice_delete", HostRpcAccess::Drive),
    ("voice_add_upload", HostRpcAccess::Drive),
    ("notebook_backup_stage", HostRpcAccess::Drive),
    ("notebook_backup_inspect_upload", HostRpcAccess::Drive),
    ("notebook_backup_restore_upload", HostRpcAccess::Drive),
    ("get_diagnostics", HostRpcAccess::Read),
    ("mcp_server_logs", HostRpcAccess::Read),
    ("feedback_redact", HostRpcAccess::Read),
    ("memory_model_present", HostRpcAccess::Read),
    ("memory_count", HostRpcAccess::Read),
    ("memory_list", HostRpcAccess::Read),
    ("memory_similar_pairs", HostRpcAccess::Read),
    ("memory_download_model", HostRpcAccess::Drive),
    ("memory_unload_model", HostRpcAccess::Drive),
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
    // Settings → Inference: the local models and the local server.
    ("list_models", HostRpcAccess::Read),
    ("get_active_model_path", HostRpcAccess::Read),
    ("get_models_dir", HostRpcAccess::Read),
    ("context_fit_ceiling", HostRpcAccess::Read),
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
    ("music_test_generation", HostRpcAccess::Drive),
    ("comfy_json", HostRpcAccess::Drive),
    ("comfy_model_catalogue", HostRpcAccess::Read),
    ("comfy_can_install_directly", HostRpcAccess::Drive),
    ("comfy_install_direct", HostRpcAccess::Drive),
    // Settings → Inference → OpenRouter's Test key, and the image and video
    // models' probes: the key's status, with the saved key.
    ("openrouter_key_status", HostRpcAccess::Drive),
    // Background tasks: their cards, Stop, and the notices a chat or Code
    // session takes when it opens in the browser.
    ("task_list", HostRpcAccess::Read),
    ("task_cancel", HostRpcAccess::Drive),
    ("task_take_notices", HostRpcAccess::Drive),
];

impl HostRpc for AppHostRpc {
    fn access(&self, cmd: &str) -> Option<HostRpcAccess> {
        COMMANDS.iter().find(|(c, _)| *c == cmd).map(|(_, a)| *a)
    }

    fn call(&self, cmd: &str, args: Value) -> HostRpcFuture {
        let app = self.0.clone();
        let cmd = cmd.to_string();
        Box::pin(async move { call(app, &cmd, args).await })
    }
}

/// The background task registry, managed once the app has set up.
fn tasks(app: &AppHandle) -> Result<tauri::State<'_, crate::tasks::BackgroundTasks>, String> {
    app.try_state::<crate::tasks::BackgroundTasks>()
        .ok_or_else(|| "Background tasks aren't ready yet.".to_string())
}

/// Settings → Network's proxy as stored: what a download a browser asks for
/// goes through, never one the browser names.
fn stored_proxy(app: &AppHandle) -> Option<crate::proxy::ProxyConfig> {
    crate::host_tools::media::setting(&app.state::<Database>(), "proxy")
        .and_then(|v| serde_json::from_value(v).ok())
}

/// A bundled image engine download (a model's files, or the upscaler) for a
/// browser, in a task of its own as [`download_model`] is.
async fn image_download(app: AppHandle, id: Option<String>) -> Result<Value, String> {
    let task_app = app.clone();
    let proxy = stored_proxy(&app);
    let task = tauri::async_runtime::spawn(async move {
        let models = task_app.state::<crate::models::ModelManager>();
        match id {
            Some(id) => {
                crate::image_models::image_model_download(task_app.clone(), models, id, proxy).await
            }
            None => {
                crate::image_models::image_upscaler_download(task_app.clone(), models, proxy).await
            }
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
async fn download_model(app: AppHandle, model_id: String) -> Result<Value, String> {
    let models = app.state::<crate::models::ModelManager>();
    let slot = models.begin_download(&format!("llm:{model_id}"))?;
    models.set_proxy(stored_proxy(&app)).await;
    let task_app = app.clone();
    let task = tauri::async_runtime::spawn(async move {
        let _slot = slot;
        let models = task_app.state::<crate::models::ModelManager>();
        models
            .download_model(&crate::models::progress(&task_app), &model_id)
            .await
    });
    let path = task
        .await
        .map_err(|e| format!("The download stopped: {e}"))??;
    to_json(path.to_string_lossy().to_string())
}

/// Settings → Inference's Start, Restart and Stop Server, for a browser.
async fn llama_server_action(app: AppHandle, action: &str) -> Result<Value, String> {
    match action {
        "start" | "restart" => {
            let db = app.state::<Database>().inner().clone();
            to_json(crate::server::restart_from_settings(&app, &db).await?)
        }
        "stop" => {
            app.state::<crate::server::LlamaServer>().stop().await?;
            Ok(Value::Null)
        }
        other => Err(format!("Unknown server action: {other}")),
    }
}

async fn call(app: AppHandle, cmd: &str, args: Value) -> Result<Value, String> {
    match cmd {
        "task_list" => {
            let a: TaskOwner = parse(args)?;
            to_json(tasks(&app)?.list(a.owner.as_deref()))
        }
        "task_cancel" => {
            let a: CallId = parse(args)?;
            to_json(tasks(&app)?.cancel(&a.id))
        }
        "task_take_notices" => {
            let a: TaskOwned = parse(args)?;
            to_json(tasks(&app)?.take_notices(&a.owner))
        }
        "list_models" => to_json(
            app.state::<crate::models::ModelManager>()
                .list_models()
                .await,
        ),
        "get_active_model_path" => {
            let a: ActiveModel = parse(args)?;
            to_json(crate::models::get_active_model_path(
                app.state(),
                a.preferred_filename,
            ))
        }
        "get_models_dir" => to_json(crate::models::get_models_dir(app.state())),
        "context_fit_ceiling" => {
            let a: ContextFit = parse(args)?;
            to_json(crate::models::context_fit_ceiling(
                app.state(),
                a.model_id,
                a.vram_mb,
                a.mtp,
                a.mmproj_on_cpu,
                a.ram_offload,
                a.parallel,
                a.kv_cache_quant,
            ))
        }
        "hardware_detect" => to_json(crate::hardware::hardware_detect(app).await),
        "download_status" => to_json(crate::models::download_status(app.state())),
        "get_server_status" => {
            to_json(app.state::<crate::server::LlamaServer>().get_status().await)
        }
        "get_server_logs" => to_json(app.state::<crate::server::LlamaServer>().get_logs().await),
        "download_model" => {
            let a: ModelId = parse(args)?;
            download_model(app, a.model_id).await
        }
        "cancel_download" => {
            app.state::<crate::models::ModelManager>()
                .cancel_download()
                .await;
            Ok(Value::Null)
        }
        "delete_model" => {
            let a: ModelFile = parse(args)?;
            app.state::<crate::models::ModelManager>()
                .delete_model(&a.filename)
                .await?;
            Ok(Value::Null)
        }
        "llama_server_action" => {
            let a: ServerAction = parse(args)?;
            llama_server_action(app, &a.action).await
        }
        "image_engine_status" => to_json(
            crate::image_engine::image_engine_status(app.clone(), app.state())
                .await
                .map_err(|()| "The image engine's status is unknown.".to_string())?,
        ),
        "image_engine_logs" => to_json(
            crate::image_engine::image_engine_logs(app.state())
                .await
                .unwrap_or_default(),
        ),
        "image_models" => to_json(crate::image_models::image_models(app.state())),
        "image_upscaler" => to_json(crate::image_models::image_upscaler(app.state())),
        "image_engine_start" => {
            let a: EngineStart = parse(args)?;
            crate::image_engine::image_engine_start(
                app.clone(),
                app.state(),
                app.state(),
                a.model_id,
            )
            .await
            .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        "image_engine_stop" => {
            let _ = crate::image_engine::image_engine_stop(app.state()).await;
            Ok(Value::Null)
        }
        "image_model_download" => {
            let a: CallId = parse(args)?;
            image_download(app, Some(a.id)).await
        }
        "image_model_delete" => {
            let a: CallId = parse(args)?;
            crate::image_models::image_model_delete(app.state(), a.id).await?;
            Ok(Value::Null)
        }
        "image_upscaler_download" => image_download(app, None).await,
        "image_test_generation" => {
            let a: CallId = parse(args)?;
            let db = app.state::<Database>().inner().clone();
            to_json(
                crate::host_tools::media::image::test_generation(
                    &crate::host_tools::media::media_host(&app),
                    &db,
                    &a.id,
                )
                .await?,
            )
        }
        "music_test_generation" => {
            let db = app.state::<Database>().inner().clone();
            to_json(
                crate::host_tools::media::music::test_clip(
                    &crate::host_tools::media::media_host(&app),
                    &db,
                )
                .await?,
            )
        }
        "openrouter_key_status" => {
            let a: KeyOnly = parse(args)?;
            openrouter_key_status(&app, &a.api_key).await
        }
        "comfy_model_catalogue" => to_json(crate::comfy_models::comfy_model_catalogue()),
        "comfy_can_install_directly" => {
            let a: ComfyServer = parse(args)?;
            let key = resolve_key(&app, &a.base_url, a.api_key).await?;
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
            let key = resolve_key(&app, &a.base_url, a.api_key)
                .await?
                .unwrap_or_default();
            let proxy = stored_proxy(&app);
            let task_app = app.clone();
            // In a task of its own, as the other downloads: a browser that
            // closes doesn't stop it.
            let task = tauri::async_runtime::spawn(async move {
                crate::comfy_models::comfy_install_direct(
                    task_app.clone(),
                    task_app.state(),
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
            crate::image_models::image_upscaler_delete(app.state()).await?;
            Ok(Value::Null)
        }
        "voices_list" => crate::voices::voices_list(app).and_then(to_json),
        "voice_set_ref_text" => {
            let a: VoiceRefText = parse(args)?;
            crate::voices::voice_set_ref_text(app, a.id, a.ref_text).and_then(to_json)
        }
        "voice_delete" => {
            let a: VoiceId = parse(args)?;
            crate::voices::voice_delete(app, a.id).map(|()| Value::Null)
        }
        "voice_add_upload" => {
            let a: VoiceAddUpload = parse(args)?;
            let path = staging::path_in(&staging::dir(&app)?, &a.upload)?;
            let overrides = stored_overrides(&app);
            let voice = crate::voices::voice_add_file(
                app,
                path.to_string_lossy().into_owned(),
                a.name,
                a.consent,
                overrides,
            )
            .await?;
            let _ = std::fs::remove_file(&path);
            to_json(voice)
        }
        "notebook_backup_stage" => {
            let (id, path) = staging::reserve_in(&staging::dir(&app)?, "backup.zip");
            let counts = crate::notebook_files::backup::notebook_backup_create(
                app.clone(),
                app.state::<Database>(),
                path.to_string_lossy().into_owned(),
            )
            .await?;
            Ok(json!({ "id": id, "counts": counts }))
        }
        "notebook_backup_inspect_upload" => {
            let a: Upload = parse(args)?;
            let path = staging::path_in(&staging::dir(&app)?, &a.upload)?;
            crate::notebook_files::backup::notebook_backup_inspect(
                app.state::<Database>(),
                path.to_string_lossy().into_owned(),
            )
            .await
            .and_then(to_json)
        }
        "notebook_backup_restore_upload" => {
            let a: RestoreUpload = parse(args)?;
            let path = staging::path_in(&staging::dir(&app)?, &a.upload)?;
            let result = crate::notebook_files::backup::notebook_backup_restore(
                app.clone(),
                app.state::<Database>(),
                path.to_string_lossy().into_owned(),
                a.mode,
            )
            .await?;
            let _ = std::fs::remove_file(&path);
            to_json(result)
        }
        "get_diagnostics" => {
            let d = crate::feedback::get_diagnostics(
                app.clone(),
                app.state(),
                app.state(),
                app.state(),
                app.state(),
                app.state(),
                app.state(),
            )
            .await
            .map_err(|()| "Couldn't gather the diagnostics.".to_string())?;
            to_json(d)
        }
        "mcp_server_logs" => {
            let a: McpLogs = parse(args)?;
            let lines =
                crate::integrations::mcp::commands::mcp_server_logs(app.state(), a.id).await?;
            to_json(lines)
        }
        // The browser's own lines, made fit for a public issue. Secrets kept
        // inline in its settings aren't taken from it: a browser has none.
        "feedback_redact" => {
            let a: Lines = parse(args)?;
            to_json(crate::feedback::feedback_redact(a.lines, None))
        }
        "memory_model_present" => {
            to_json(crate::memory::commands::memory_model_present(app).await?)
        }
        "memory_count" => to_json(crate::memory::commands::memory_count(app.state()).await?),
        "memory_list" => {
            let a: MemoryPage = parse(args)?;
            let page =
                crate::memory::commands::memory_list(app.state(), a.offset, a.limit, a.filter)
                    .await?;
            to_json(page)
        }
        "memory_similar_pairs" => {
            let a: MemoryPairs = parse(args)?;
            let pairs = crate::memory::commands::memory_similar_pairs(
                app.state(),
                a.min_similarity,
                a.limit,
            )
            .await?;
            to_json(pairs)
        }
        "memory_download_model" => {
            crate::memory::commands::memory_download_model(app).await?;
            Ok(Value::Null)
        }
        "memory_unload_model" => {
            crate::memory::commands::memory_unload_model().await?;
            Ok(Value::Null)
        }
        "memory_extract_cancel" => {
            crate::memory::commands::memory_extract_cancel(app.state()).await?;
            Ok(Value::Null)
        }
        "memory_update" => {
            let a: MemoryEdit = parse(args)?;
            let changed =
                crate::memory::commands::memory_update(app.clone(), app.state(), a.id, a.content)
                    .await?;
            to_json(changed)
        }
        "memory_delete" => {
            let a: VoiceId = parse(args)?;
            to_json(crate::memory::commands::memory_delete(app.state(), a.id).await?)
        }
        "memory_delete_all" => {
            to_json(crate::memory::commands::memory_delete_all(app.state()).await?)
        }
        "memory_merge" => {
            let a: MemoryMerge = parse(args)?;
            crate::memory::commands::memory_merge(
                app.clone(),
                app.state(),
                a.keep_id,
                a.delete_ids,
                a.content,
            )
            .await?;
            Ok(Value::Null)
        }
        "notebook_semantic_status" => to_json(
            crate::notebook_files::commands::notebook_semantic_status(app.clone(), app.state())
                .await?,
        ),
        "notebook_embed_pending" => {
            let a: EmbedPending = parse(args)?;
            let left = crate::notebook_files::commands::notebook_embed_pending(
                app.clone(),
                app.state(),
                a.limit,
            )
            .await?;
            to_json(left)
        }
        "agent_feedback_list" => to_json(crate::agent_feedback::agent_feedback_list(app).await?),
        "agent_feedback_clear" => {
            crate::agent_feedback::agent_feedback_clear(app).await?;
            Ok(Value::Null)
        }
        // The redacted zip, written where the browser can download it rather
        // than into this computer's Downloads.
        "agent_feedback_export_stage" => {
            let a: FeedbackExport = parse(args)?;
            let saved =
                crate::agent_feedback::agent_feedback_export(app.clone(), a.summary, a.reports)
                    .await?;
            let from = std::path::PathBuf::from(&saved.path);
            let name = from
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "haruspex-model-feedback.zip".to_string());
            let (id, to) = staging::reserve_in(&staging::dir(&app)?, &name);
            std::fs::rename(&from, &to)
                .or_else(|_| std::fs::copy(&from, &to).map(|_| ()))
                .map_err(|e| format!("Can't stage the reports: {e}"))?;
            let _ = std::fs::remove_file(&from);
            Ok(json!({ "id": id, "name": name, "count": saved.count }))
        }
        "list_audio_input_devices" => to_json(crate::audio::list_audio_input_devices()?),
        "list_audio_output_devices" => to_json(crate::audio::list_audio_output_devices()?),
        "audio_cache_size" => {
            to_json(crate::audio_cache::commands::audio_cache_size(app.state()).await?)
        }
        "audio_cache_clear" => {
            crate::audio_cache::commands::audio_cache_clear(app.clone(), app.state()).await?;
            Ok(Value::Null)
        }
        "whisper_video_model_path" => to_json(crate::models::whisper_video_model_path(app.state())),
        "video_binaries_status" => {
            to_json(crate::video::commands::video_binaries_status(stored_overrides(&app)).await)
        }
        "video_encoders_test" => to_json(
            crate::video::commands::video_encoders_test(app.clone(), stored_overrides(&app))
                .await?,
        ),
        "media_shims_set" => {
            let a: Shims = parse(args)?;
            to_json(crate::video::commands::media_shims_set(app, a.enabled).await?)
        }
        "probe_inference_server" | "server_models_list" | "speech_server_models" => {
            let a: ServerProbe = parse(args)?;
            let key = resolve_key(&app, &a.base_url, a.api_key).await?;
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
            call.api_key = resolve_key(&app, &call.base_url, Some(call.api_key.clone()))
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
                crate::memory::commands::conversation_memory_cursor(app.state(), a.conversation_id)
                    .await?,
            )
        }
        "conversation_set_memory_enabled" => {
            let a: ConversationMemory = parse(args)?;
            crate::memory::commands::conversation_set_memory_enabled(
                app.state(),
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
    fn only_a_key_settings_pairs_with_openrouter_is_sent_there() {
        use haruspex_core::settings::{put_section_value, SettingsSection};
        let db = Database::open_in_memory();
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
    fn every_command_has_an_arm() {
        // The `_` arm answers "Unknown", so a listed command without its own
        // arm would fail every call. Each name appears in `call` as a match arm.
        let src = include_str!("host_rpc.rs");
        let body = src.split("async fn call(").nth(1).unwrap();
        for (cmd, _) in COMMANDS {
            assert!(body.contains(&format!("\"{cmd}\" =>")), "{cmd}");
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
