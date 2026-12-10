//! `haruspex_services::comfy_models`, with its Tauri commands.

pub use haruspex_services::comfy_models::*;
use tauri::AppHandle;

use crate::models::ModelManager;

#[tauri::command]
pub fn comfy_model_catalogue() -> Vec<ComfyModelSet> {
    haruspex_services::comfy_models::comfy_model_catalogue()
}

/// Whether Haruspex can write the server's model folders directly.
#[tauri::command]
pub async fn comfy_can_install_directly(base_url: String, api_key: String) -> bool {
    haruspex_services::comfy_models::comfy_can_install_directly(base_url, api_key).await
}

/// Download the files `family` is missing into the server's own folders,
/// verified, through the LLM download path (progress, resume, cancel, proxy).
/// Returns the filenames it installed.
#[tauri::command]
pub async fn comfy_install_direct(
    app: AppHandle,
    state: tauri::State<'_, ModelManager>,
    base_url: String,
    api_key: String,
    family: String,
    proxy: Option<crate::proxy::ProxyConfig>,
) -> Result<Vec<String>, String> {
    haruspex_services::comfy_models::comfy_install_direct(
        &crate::models::progress(&app),
        &state,
        base_url,
        api_key,
        family,
        proxy,
    )
    .await
}
