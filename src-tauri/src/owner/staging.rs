//! Files on their way between a browser and this computer live in
//! `haruspex_services::owner::staging`; this adds the app-cache-dir lookup.

pub use haruspex_services::owner::staging::*;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

pub fn dir(app: &AppHandle) -> Result<PathBuf, String> {
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|e| format!("No cache folder: {e}"))?;
    dir_in(&cache)
}
