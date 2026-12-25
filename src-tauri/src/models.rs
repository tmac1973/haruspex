//! `haruspex_services::models`, with its Tauri commands.

pub use haruspex_services::models::*;

use haruspex_core::events::EventBus;
pub use haruspex_services::whisper::WHISPER_VIDEO_MODEL;
use log::info;
use tauri::{AppHandle, Emitter};

#[tauri::command]
pub async fn list_models(state: tauri::State<'_, ModelManager>) -> Result<Vec<ModelInfo>, ()> {
    Ok(state.list_models().await)
}

#[tauri::command]
pub fn models_wizard_mtp(model_id: String, vram_mb: Option<u64>, context_size: u32) -> bool {
    haruspex_services::models::models_wizard_mtp(&model_id, vram_mb, context_size)
}

#[tauri::command]
pub fn recommended_context_size(
    model_id: String,
    vram_mb: Option<u64>,
    mtp: Option<bool>,
    mmproj_on_cpu: Option<bool>,
    ram_offload: Option<bool>,
    parallel: Option<u32>,
    kv_cache_quant: Option<String>,
) -> u32 {
    haruspex_services::models::recommended_context_size(
        model_id,
        vram_mb,
        mtp,
        mmproj_on_cpu,
        ram_offload,
        parallel,
        kv_cache_quant,
    )
}

#[tauri::command]
pub fn models_ram_offload_context(
    model_id: String,
    vram_mb: Option<u64>,
    mtp: Option<bool>,
    mmproj_on_cpu: Option<bool>,
    parallel: Option<u32>,
    kv_cache_quant: Option<String>,
) -> Option<u32> {
    haruspex_services::models::models_ram_offload_context(
        &model_id,
        vram_mb,
        mtp,
        mmproj_on_cpu,
        parallel,
        kv_cache_quant,
    )
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn context_fit_ceiling(
    state: tauri::State<'_, ModelManager>,
    model_id: String,
    vram_mb: Option<u64>,
    mtp: Option<bool>,
    mmproj_on_cpu: Option<bool>,
    ram_offload: Option<bool>,
    parallel: Option<u32>,
    kv_cache_quant: Option<String>,
) -> Option<u32> {
    haruspex_services::models::context_fit_ceiling(
        &state,
        model_id,
        vram_mb,
        mtp,
        mmproj_on_cpu,
        ram_offload,
        parallel,
        kv_cache_quant,
    )
}

#[tauri::command]
pub async fn download_model(
    app: AppHandle,
    state: tauri::State<'_, ModelManager>,
    model_id: String,
    proxy: Option<crate::proxy::ProxyConfig>,
) -> Result<String, String> {
    let _slot = state.begin_download(&format!("llm:{model_id}"))?;
    state.set_proxy(proxy).await;
    let path = state.download_model(&progress(&app), &model_id).await?;
    Ok(path.to_string_lossy().to_string())
}

#[tauri::command]
pub fn download_status(state: tauri::State<'_, ModelManager>) -> Option<String> {
    haruspex_services::models::download_status(&state)
}

#[tauri::command]
pub async fn cancel_download(state: tauri::State<'_, ModelManager>) -> Result<(), ()> {
    state.cancel_download().await;
    Ok(())
}

#[tauri::command]
pub async fn import_model(
    state: tauri::State<'_, ModelManager>,
    path: String,
) -> Result<ModelInfo, String> {
    haruspex_services::models::import_model(&state, path).await
}

#[tauri::command]
pub fn get_models_dir(state: tauri::State<'_, ModelManager>) -> String {
    haruspex_services::models::get_models_dir(&state)
}

#[tauri::command]
pub async fn has_any_model(state: tauri::State<'_, ModelManager>) -> Result<bool, ()> {
    Ok(haruspex_services::models::has_any_model(&state).await)
}

#[tauri::command]
pub fn get_active_model_path(
    state: tauri::State<'_, ModelManager>,
    preferred_filename: Option<String>,
) -> Option<String> {
    haruspex_services::models::get_active_model_path(&state, preferred_filename)
}

#[tauri::command]
pub async fn delete_model(
    state: tauri::State<'_, ModelManager>,
    filename: String,
) -> Result<(), String> {
    haruspex_services::models::delete_model(&state, filename).await
}

#[tauri::command]
pub fn get_whisper_model_path(state: tauri::State<'_, ModelManager>) -> Option<String> {
    haruspex_services::models::get_whisper_model_path(&state)
}

#[tauri::command]
pub async fn download_whisper_model(
    app: AppHandle,
    state: tauri::State<'_, ModelManager>,
) -> Result<String, String> {
    let path = download_whisper(
        &state,
        &progress(&app),
        "ggml-base.en.bin",
        &WHISPER_BASE,
        ("Downloading speech model", "Verifying speech model"),
    )
    .await?;
    info!("Whisper model downloaded successfully");
    Ok(path)
}

#[tauri::command]
pub fn whisper_video_model_path(state: tauri::State<'_, ModelManager>) -> Option<String> {
    haruspex_services::models::whisper_video_model_path(&state)
}

#[tauri::command]
pub async fn whisper_video_model_download(
    app: AppHandle,
    state: tauri::State<'_, ModelManager>,
) -> Result<String, String> {
    let path = download_whisper(
        &state,
        &progress(&app),
        WHISPER_VIDEO_MODEL,
        &WHISPER_VIDEO,
        (
            "Downloading the transcription model",
            "Verifying the transcription model",
        ),
    )
    .await?;
    info!("Video whisper model downloaded");
    Ok(path)
}

#[tauri::command]
pub fn whisper_vad_model_path(state: tauri::State<'_, ModelManager>) -> Option<String> {
    haruspex_services::models::whisper_vad_model_path(&state)
}

#[tauri::command]
pub async fn whisper_vad_model_download(
    app: AppHandle,
    state: tauri::State<'_, ModelManager>,
) -> Result<String, String> {
    let path = download_whisper(
        &state,
        &progress(&app),
        WHISPER_VAD_MODEL,
        &WHISPER_VAD,
        (
            "Downloading the speech detector",
            "Verifying the speech detector",
        ),
    )
    .await?;
    info!("Whisper VAD model downloaded");
    Ok(path)
}

#[tauri::command]
pub fn voice_turn_model_path(state: tauri::State<'_, ModelManager>) -> Option<String> {
    haruspex_services::models::voice_turn_model_path(&state)
}

#[tauri::command]
pub async fn voice_turn_model_download(
    app: AppHandle,
    state: tauri::State<'_, ModelManager>,
) -> Result<String, String> {
    let path =
        haruspex_services::models::voice_turn_model_download(&state, &progress(&app)).await?;
    info!("Turn detector downloaded");
    Ok(path)
}

/// The app's model folder, announcing on `bus`.
pub fn manager(app: &AppHandle, bus: EventBus) -> Result<ModelManager, String> {
    let data = crate::app_paths::data_dir(app)?;
    Ok(ModelManager::new_in(&data, bus))
}

/// Download progress, sent to the window as `download-progress`.
pub fn progress(app: &AppHandle) -> impl Fn(DownloadProgress) + Send + Sync {
    let app = app.clone();
    move |p: DownloadProgress| {
        let _ = app.emit("download-progress", p);
    }
}
