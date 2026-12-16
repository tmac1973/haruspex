//! The caches' shared file handling lives in `haruspex_services::blob_cache`;
//! this adds the app-data-dir lookup.

pub use haruspex_services::blob_cache::*;
use std::path::PathBuf;
use tauri::AppHandle;

/// `<app_data_dir>/<folder>/`, created if absent. `what` names the cache in
/// errors ("image", "audio").
pub fn cache_dir(app: &AppHandle, folder: &str, what: &str) -> Result<PathBuf, String> {
    let data = crate::app_paths::data_dir(app)?;
    cache_dir_in(&data, folder, what)
}
