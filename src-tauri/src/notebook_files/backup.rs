//! Notebook backups live in `haruspex_services::notebook_files::backup`;
//! these are their commands.

pub use haruspex_services::notebook_files::backup::*;

use crate::db::{Database, RestoreMode};
use haruspex_services::notebook_files::backup as service;
use tauri::{AppHandle, Manager};

#[tauri::command]
pub async fn notebook_backup_create(
    app: AppHandle,
    state: tauri::State<'_, Database>,
    path: String,
) -> Result<Counts, String> {
    service::create_in(&state, super::dir(&app)?, path).await
}

#[tauri::command]
pub async fn notebook_backup_inspect(
    state: tauri::State<'_, Database>,
    path: String,
) -> Result<BackupInfo, String> {
    service::inspect(&state, path).await
}

#[tauri::command]
pub async fn notebook_backup_restore(
    app: AppHandle,
    state: tauri::State<'_, Database>,
    path: String,
    mode: RestoreMode,
) -> Result<RestoreResult, String> {
    let data = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("No app data folder: {e}"))?;
    service::restore_in(&state, super::dir(&app)?, &data, path, mode).await
}
