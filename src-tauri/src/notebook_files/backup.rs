//! Notebook backups live in `haruspex_services::notebook_files::backup`;
//! these are their commands.

pub use haruspex_services::notebook_files::backup::*;

use crate::db::{RestoreMode, UserDb};
use haruspex_services::notebook_files::backup as service;
use tauri::AppHandle;

#[tauri::command]
pub async fn notebook_backup_create(
    app: AppHandle,
    state: tauri::State<'_, UserDb>,
    path: String,
) -> Result<Counts, String> {
    service::create_in(&state, super::dir(&app)?, path).await
}

#[tauri::command]
pub async fn notebook_backup_inspect(
    state: tauri::State<'_, UserDb>,
    path: String,
) -> Result<BackupInfo, String> {
    service::inspect(&state, path).await
}

#[tauri::command]
pub async fn notebook_backup_restore(
    app: AppHandle,
    state: tauri::State<'_, UserDb>,
    path: String,
    mode: RestoreMode,
) -> Result<RestoreResult, String> {
    let data = crate::app_paths::data_dir(&app)?;
    service::restore_in(&state, super::dir(&app)?, &data, path, mode).await
}
