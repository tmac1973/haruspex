//! Sidecar lifecycle lives in `haruspex_services::sidecar_util`; this adds
//! the app's resource folder and orphan registry.

pub use haruspex_services::sidecar_util::*;

use crate::sidecar_process::sidecar_registry;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

/// The app's resource folder and sidecar registry, for spawning a sidecar.
pub fn sidecar_host(app: &AppHandle) -> SidecarHost {
    SidecarHost {
        resource_dir: app.path().resource_dir().ok(),
        registry: sidecar_registry(app),
    }
}

/// Where bundled resources are looked for; see
/// [`haruspex_services::sidecar_util::resource_roots`].
pub fn resource_roots(app: &AppHandle) -> Vec<PathBuf> {
    haruspex_services::sidecar_util::resource_roots(app.path().resource_dir().ok().as_deref())
}

/// Apply the app's shared-library search path to a sidecar command.
pub fn with_library_paths(cmd: &mut std::process::Command, app: &AppHandle) {
    haruspex_services::sidecar_util::with_library_paths(
        cmd,
        app.path().resource_dir().ok().as_deref(),
    );
}
