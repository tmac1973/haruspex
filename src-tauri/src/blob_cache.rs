//! The caches' shared file handling lives in `haruspex_services::blob_cache`;
//! this adds the app-data-dir lookup.

pub use haruspex_services::blob_cache::*;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

/// `<app_data_dir>/<folder>/`, created if absent. `what` names the cache in
/// errors ("image", "audio").
pub fn cache_dir(app: &AppHandle, folder: &str, what: &str) -> Result<PathBuf, String> {
    let data = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data dir: {}", e))?;
    cache_dir_in(&data, folder, what)
}
