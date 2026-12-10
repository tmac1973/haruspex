//! The bundled image engine lives in `haruspex_services::image_engine`; this
//! adds the commands.
//!
//! Deliberately small ones rather than one that does everything: the
//! Settings panel starts, stops, polls status and reads logs independently,
//! the same affordances the TTS section already gives koko.

pub use haruspex_services::image_engine::*;

use tauri::{AppHandle, Manager};

/// Where the engine runs in the desktop app.
pub fn engine_host(app: &AppHandle) -> EngineHost {
    EngineHost {
        sidecars: crate::sidecar_util::sidecar_host(app),
        local_data_dir: app.path().app_local_data_dir().ok(),
    }
}

#[tauri::command]
pub async fn image_engine_start(
    app: AppHandle,
    state: tauri::State<'_, ImageEngine>,
    models: tauri::State<'_, crate::models::ModelManager>,
    model_id: String,
) -> Result<(), ImageEngineError> {
    state
        .start(&engine_host(&app), models.models_dir(), &model_id)
        .await
}

#[tauri::command]
pub async fn image_engine_stop(state: tauri::State<'_, ImageEngine>) -> Result<(), ()> {
    state.stop().await;
    Ok(())
}

/// Status plus which weights are loaded, in one call: the UI shows them on
/// one line and two commands would let them disagree.
#[tauri::command]
pub async fn image_engine_status(
    app: AppHandle,
    state: tauri::State<'_, ImageEngine>,
) -> Result<ImageEngineStatus, ()> {
    Ok(ImageEngineStatus {
        status: state.status().await,
        model: state.loaded_model().await,
        available: available(app.path().resource_dir().ok().as_deref()),
    })
}

/// A request to the engine on `path`; see [`request`].
#[tauri::command]
pub async fn image_engine_request(
    path: String,
    body: String,
    timeout_ms: u64,
) -> Result<String, String> {
    request(path, body, timeout_ms).await
}

/// Upscale a base64 picture ×4; see [`upscale_picture`].
#[tauri::command]
pub async fn image_engine_upscale(
    app: AppHandle,
    models: tauri::State<'_, crate::models::ModelManager>,
    image: String,
    timeout_ms: u64,
) -> Result<String, String> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(image.trim())
        .map_err(|e| format!("The picture to upscale is not base64: {e}"))?;
    upscale_picture(&engine_host(&app), models.models_dir(), &bytes, timeout_ms).await
}

#[tauri::command]
pub async fn image_engine_logs(state: tauri::State<'_, ImageEngine>) -> Result<Vec<String>, ()> {
    Ok(state.logs().await)
}

/// Empty the engine's log, for the log viewer's Clear.
#[tauri::command]
pub async fn image_engine_clear_logs(state: tauri::State<'_, ImageEngine>) -> Result<(), ()> {
    state.clear_logs().await;
    Ok(())
}
