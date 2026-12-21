//! Restoring a whole backup from the window (Settings → General → Restore a
//! backup). The window checks the file, then stages it and restarts: the
//! restore runs at the next start, before the database opens
//! (`haruspex_services::backup::staged`).

use std::path::PathBuf;

use haruspex_services::backup::job;
use haruspex_services::backup::staged::{self, Outcome, Summary};
use tauri::AppHandle;

/// What the backup at `path` holds, checked as a restore would check it.
#[tauri::command]
pub async fn backup_inspect(path: String) -> Result<Summary, String> {
    tauri::async_runtime::spawn_blocking(move || staged::inspect(&PathBuf::from(path)))
        .await
        .map_err(|e| e.to_string())?
}

/// The Back up job's backups in the folder at `path`, newest first.
#[tauri::command]
pub async fn backup_list(path: String) -> Result<Vec<Summary>, String> {
    tauri::async_runtime::spawn_blocking(move || job::list(&PathBuf::from(path)))
        .await
        .map_err(|e| e.to_string())?
}

/// Stage the backup at `path` and restart Haruspex to restore it, with its
/// saved secrets when `passphrase` opens them.
#[tauri::command]
pub async fn backup_restore_stage(
    app: AppHandle,
    path: String,
    passphrase: Option<String>,
) -> Result<(), String> {
    let data = crate::app_paths::data_dir(&app)?;
    let summary = tauri::async_runtime::spawn_blocking(move || {
        staged::stage(&data, &PathBuf::from(path), passphrase.as_deref())
    })
    .await
    .map_err(|e| e.to_string())??;
    log::info!("[restore] staged {}; restarting", summary.file);
    app.request_restart();
    Ok(())
}

/// How the last staged restore went, once.
#[tauri::command]
pub fn backup_restore_outcome(app: AppHandle) -> Result<Option<Outcome>, String> {
    Ok(staged::take_outcome(&crate::app_paths::data_dir(&app)?))
}
