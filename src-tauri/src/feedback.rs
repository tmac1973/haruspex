//! Diagnostics for the in-app feedback button; the logic lives in
//! `haruspex_services::feedback`, and these are its commands.

pub use haruspex_services::feedback::*;

use crate::db::InstanceDb;
use crate::server::LlamaServer;
use crate::tts::TtsEngine;
use crate::whisper::WhisperServer;

#[tauri::command]
pub async fn get_diagnostics(
    app: tauri::AppHandle,
    llama: tauri::State<'_, LlamaServer>,
    image_engine: tauri::State<'_, crate::image_engine::ImageEngine>,
    whisper: tauri::State<'_, WhisperServer>,
    tts: tauri::State<'_, TtsEngine>,
    web: tauri::State<'_, crate::proxy::WebHandles>,
    db: tauri::State<'_, InstanceDb>,
) -> Result<Diagnostics, ()> {
    Ok(diagnostics(
        env!("CARGO_PKG_VERSION"),
        &llama,
        &image_engine,
        &whisper,
        tts.get_logs().await,
        &web,
        &db,
        &crate::server::get_llama_crash_log(app),
    )
    .await)
}

/// The webview's debug log, redacted as the Rust logs are for a report.
/// `inline` is the secrets the webview's settings hold inline (no secret
/// store on this computer): Rust never stores those, so it learns them here.
#[tauri::command]
pub fn feedback_redact(lines: Vec<String>, inline: Option<Vec<String>>) -> Vec<String> {
    haruspex_services::feedback::feedback_redact(lines, inline)
}

/// Where a file for an issue is saved without asking: Downloads, or the home
/// folder when there is none. No save dialog, since GTK's file chooser once
/// crashed the app in glycin while loading thumbnails (2026-10-26).
pub(crate) fn downloads_dir(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    use tauri::Manager;
    app.path()
        .download_dir()
        .or_else(|_| app.path().home_dir())
        .map_err(|e| format!("no Downloads or home folder: {e}"))
}

/// Save `contents` into Downloads as `stem.extension`, never over an earlier
/// file. Returns the path. The diagnostics bundle a Report issue button
/// leaves for the user to drag onto the issue.
#[tauri::command]
pub async fn feedback_save_download(
    app: tauri::AppHandle,
    stem: String,
    extension: String,
    contents: String,
) -> Result<String, String> {
    save_download_in(downloads_dir(&app)?, stem, extension, contents).await
}

#[tauri::command]
pub async fn save_export_file(path: String, contents: String) -> Result<(), String> {
    haruspex_services::feedback::save_export_file(path, contents).await
}
