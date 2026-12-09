//! The orphan registry lives in `haruspex-services` (see its `orphans`
//! module). This module re-exports it and adds what takes an `AppHandle`.

pub use haruspex_services::orphans::*;

use std::path::PathBuf;
use tauri::{AppHandle, Manager};

fn app_data(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map_err(|e| format!("no app data dir: {e}"))
}

/// `<app_data>/<kind>/running.json`.
pub fn registry_path(app: &AppHandle, kind: &str) -> Result<PathBuf, String> {
    registry_path_in(&app_data(app)?, kind)
}

/// Kill every recorded process of `kind` that is still alive and still ours,
/// then clear the registry. See [`sweep_in`].
pub fn sweep(app: &AppHandle, kind: &str) -> Vec<String> {
    match app_data(app) {
        Ok(dir) => sweep_in(&dir, kind),
        Err(_) => Vec::new(),
    }
}
