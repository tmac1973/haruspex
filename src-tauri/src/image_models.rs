//! The bundled engine's image models live in
//! `haruspex_services::image_models`; this adds the commands that list,
//! download and delete them.

pub use haruspex_services::image_models::*;

use haruspex_services::image_models as service;
use tauri::AppHandle;

use crate::models::ModelManager;

#[tauri::command]
pub fn image_models(state: tauri::State<'_, ModelManager>) -> Vec<ImageModelInfo> {
    service::image_models(&state)
}

#[tauri::command]
pub async fn image_model_recommended(vram_mb: u32) -> String {
    service::image_model_recommended(vram_mb).await
}

/// Download every file of one entry that is not already on disk, each
/// verified. Progress arrives as `download-progress` events, one file at a time.
#[tauri::command]
pub async fn image_model_download(
    app: AppHandle,
    state: tauri::State<'_, ModelManager>,
    id: String,
    proxy: Option<crate::proxy::ProxyConfig>,
) -> Result<(), String> {
    service::image_model_download(&crate::models::progress(&app), &state, id, proxy).await
}

#[tauri::command]
pub fn image_upscaler(state: tauri::State<'_, ModelManager>) -> UpscalerInfo {
    service::image_upscaler(&state)
}

/// Download the upscaler, verified, with `download-progress` events.
#[tauri::command]
pub async fn image_upscaler_download(
    app: AppHandle,
    state: tauri::State<'_, ModelManager>,
    proxy: Option<crate::proxy::ProxyConfig>,
) -> Result<(), String> {
    service::image_upscaler_download(&crate::models::progress(&app), &state, proxy).await
}

/// Delete the upscaler. The engine restarts without it on its next start,
/// since its arguments change.
#[tauri::command]
pub async fn image_upscaler_delete(state: tauri::State<'_, ModelManager>) -> Result<(), String> {
    service::image_upscaler_delete(&state).await
}

/// Delete an entry's files. Stopping the engine first is the caller's job —
/// the engine holds them open while it runs.
#[tauri::command]
pub async fn image_model_delete(
    state: tauri::State<'_, ModelManager>,
    id: String,
) -> Result<(), String> {
    service::image_model_delete(&state, id).await
}
