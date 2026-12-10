//! The app log lives in `haruspex_services::app_log`; these are its commands.

pub use haruspex_services::app_log::*;

use tauri::Manager;

fn data_dir(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    app.path()
        .app_data_dir()
        .map_err(|e| format!("no app data dir: {e}"))
}

/// The buffer for the App log viewer, with every secret value seen this
/// session blanked too: the webview may hold none of them.
#[tauri::command]
pub async fn get_app_logs() -> Vec<String> {
    haruspex_services::app_log::get_app_logs()
}

#[tauri::command]
pub async fn clear_app_logs() {
    haruspex_services::app_log::clear_app_logs();
}

/// The mirror file's path, or None when mirroring is off for this build.
#[tauri::command]
pub async fn debug_log_file_path(app: tauri::AppHandle) -> Result<Option<String>, String> {
    if !debug_log_file_enabled() {
        return Ok(None);
    }
    debug_log_file_path_in(&data_dir(&app)?)
}

#[tauri::command]
pub async fn debug_log_append(
    app: tauri::AppHandle,
    lines: Vec<String>,
    inline: Option<Vec<String>>,
) -> Result<(), String> {
    if !debug_log_file_enabled() || lines.is_empty() {
        haruspex_services::secrets::note_values(&inline.unwrap_or_default());
        return Ok(());
    }
    debug_log_append_in(&data_dir(&app)?, lines, inline)
}
