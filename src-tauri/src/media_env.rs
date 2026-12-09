//! The media bundle's environment lives in `haruspex-services` (see its
//! `media_env`). This module re-exports it and adds what takes an
//! `AppHandle`.

pub use haruspex_services::media_env::*;

/// Put the shims in place, or take them away. Called by the frontend at
/// startup and whenever Settings → Video editing changes.
pub fn set_shims(app: &tauri::AppHandle, enabled: bool) -> Result<bool, String> {
    use tauri::Manager;
    let dir = app
        .path()
        .app_local_data_dir()
        .map_err(|_| "no app data folder".to_string())?;
    set_shims_in(&dir, enabled)
}
