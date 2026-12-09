//! Spawning a sidecar so that it cannot outlive the app lives in
//! `haruspex_services::sidecar_process`; this adds the app's registry path.

pub use haruspex_services::sidecar_process::*;
use std::path::PathBuf;

/// Where sidecars are recorded for the launch sweep. `None` (no app data
/// directory) degrades the sweep and never fails a spawn.
pub fn sidecar_registry(app: &tauri::AppHandle) -> Option<PathBuf> {
    crate::orphans::registry_path(app, crate::orphans::SIDECARS).ok()
}
