//! The model's own notes on Haruspex's tools; the logic lives in
//! `haruspex_services::agent_feedback`, and these are its commands.

use std::path::PathBuf;

use haruspex_services::agent_feedback as service;
pub use haruspex_services::agent_feedback::AgentFeedbackExport;
use tauri::Manager;

fn feedback_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|d| service::feedback_dir_in(&d))
        .map_err(|e| format!("no app data dir: {e}"))
}

/// Append one report. Returns the file it went into.
#[tauri::command]
pub async fn agent_feedback_append(
    app: tauri::AppHandle,
    entry: serde_json::Value,
) -> Result<String, String> {
    service::append(feedback_dir(&app)?, entry).await
}

/// The folder the reports go into, created so Open folder has somewhere to go.
#[tauri::command]
pub fn agent_feedback_dir(app: tauri::AppHandle) -> Result<String, String> {
    service::ensure_dir(&feedback_dir(&app)?)
}

/// Every report, newest first.
#[tauri::command]
pub async fn agent_feedback_list(app: tauri::AppHandle) -> Result<Vec<serde_json::Value>, String> {
    service::list(feedback_dir(&app)?).await
}

/// Write the redacted zip into Downloads (see `feedback::downloads_dir`).
#[tauri::command]
pub async fn agent_feedback_export(
    app: tauri::AppHandle,
    summary: String,
    reports: Vec<serde_json::Value>,
) -> Result<AgentFeedbackExport, String> {
    service::export(crate::feedback::downloads_dir(&app)?, summary, reports).await
}

/// Delete every report. The user confirms first, in Settings → Feedback.
#[tauri::command]
pub async fn agent_feedback_clear(app: tauri::AppHandle) -> Result<(), String> {
    service::clear(feedback_dir(&app)?).await
}
