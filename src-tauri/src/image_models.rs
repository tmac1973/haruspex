//! The bundled engine's image models live in
//! `haruspex_services::image_models`; this adds the commands that list,
//! download and delete them.

pub use haruspex_services::image_models::*;

use serde::Serialize;
use tauri::AppHandle;

use crate::models::{ModelManager, VerifiedFile};

// Tauri commands

#[tauri::command]
pub fn image_models(state: tauri::State<'_, ModelManager>) -> Vec<ImageModelInfo> {
    catalogue_with_state(state.models_dir())
}

#[tauri::command]
pub async fn image_model_recommended(vram_mb: u32) -> String {
    recommended_id(vram_mb).to_string()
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
    let entry = image_registry()
        .into_iter()
        .find(|m| m.id == id)
        .ok_or_else(|| format!("Unknown image model: {id}"))?;
    let dir = model_dir(state.models_dir(), &id);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let files: Vec<VerifiedFile> = entry
        .files
        .iter()
        .map(|f| VerifiedFile {
            url: &f.url,
            dir: &dir,
            filename: &f.filename,
            size_bytes: f.size_bytes,
            sha256: &f.sha256,
        })
        .collect();
    state
        .download_set(
            &crate::models::progress(&app),
            &format!("image:{id}"),
            proxy,
            &files,
        )
        .await?;
    remove_stale(&dir, &entry);
    Ok(())
}

/// The upscaler, for Settings → Image generation → Bundled engine.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct UpscalerInfo {
    pub filename: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
    pub license: String,
    pub license_url: String,
    pub downloaded: bool,
}

#[tauri::command]
pub fn image_upscaler(state: tauri::State<'_, ModelManager>) -> UpscalerInfo {
    UpscalerInfo {
        filename: filename_of(UPSCALER.url),
        size_bytes: UPSCALER.size_bytes,
        license: UPSCALER_LICENCE.text.into(),
        license_url: UPSCALER_LICENCE.url.into(),
        downloaded: upscaler_path(state.models_dir()).is_file(),
    }
}

/// Download the upscaler, verified, with `download-progress` events.
#[tauri::command]
pub async fn image_upscaler_download(
    app: AppHandle,
    state: tauri::State<'_, ModelManager>,
    proxy: Option<crate::proxy::ProxyConfig>,
) -> Result<(), String> {
    let dir = upscaler_dir(state.models_dir());
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let filename = filename_of(UPSCALER.url);
    let file = VerifiedFile {
        url: UPSCALER.url,
        dir: &dir,
        filename: &filename,
        size_bytes: UPSCALER.size_bytes,
        sha256: UPSCALER.sha256,
    };
    state
        .download_set(
            &crate::models::progress(&app),
            "image:upscaler",
            proxy,
            std::slice::from_ref(&file),
        )
        .await
}

/// Delete the upscaler. The engine restarts without it on its next start,
/// since its arguments change.
#[tauri::command]
pub async fn image_upscaler_delete(state: tauri::State<'_, ModelManager>) -> Result<(), String> {
    let path = upscaler_path(state.models_dir());
    if path.is_file() {
        std::fs::remove_file(&path)
            .map_err(|e| format!("Could not delete {}: {e}", path.display()))?;
    }
    Ok(())
}

/// Delete an entry's files. Stopping the engine first is the caller's job —
/// the engine holds them open while it runs.
#[tauri::command]
pub async fn image_model_delete(
    state: tauri::State<'_, ModelManager>,
    id: String,
) -> Result<(), String> {
    if !image_registry().iter().any(|m| m.id == id) {
        return Err(format!("Unknown image model: {id}"));
    }
    let dir = model_dir(state.models_dir(), &id);
    if dir.is_dir() {
        std::fs::remove_dir_all(&dir)
            .map_err(|e| format!("Could not delete {}: {e}", dir.display()))?;
    }
    Ok(())
}
