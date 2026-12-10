//! `haruspex_services::fs_tools::preview`, with its Tauri command.

pub use haruspex_services::fs_tools::preview::*;

use tauri::{AppHandle, Manager};

/// Render a deck in the working directory to PDF with LibreOffice; see
/// [`deck_pdf_in`].
#[tauri::command]
pub async fn slides_preview_pdf(
    app: AppHandle,
    workdir: String,
    rel_path: String,
) -> Result<tauri::ipc::Response, String> {
    deck_pdf(&app, &workdir, &rel_path)
        .await
        .map(tauri::ipc::Response::new)
}

/// [`slides_preview_pdf`], for a caller in Rust: the PDF's bytes.
pub async fn deck_pdf(app: &AppHandle, workdir: &str, rel_path: &str) -> Result<Vec<u8>, String> {
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|e| format!("Failed to resolve the cache dir: {e}"))?;
    deck_pdf_in(&cache, workdir, rel_path).await
}
