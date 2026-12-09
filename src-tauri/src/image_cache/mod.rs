//! On-disk cache for images the model puts in its answers. The files, the
//! fetch and the licence rules are `haruspex_services::image_cache`; this adds
//! the app-data-dir lookup, the `haruspex-img://` scheme (`protocol.rs`) and
//! the commands.

pub mod commands;
pub mod protocol;

pub use haruspex_services::image_cache::*;

use std::path::PathBuf;
use tauri::{AppHandle, Manager};

/// `<app_data_dir>/images/`, created if absent.
pub fn cache_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let data = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data dir: {}", e))?;
    cache_dir_in(&data)
}
