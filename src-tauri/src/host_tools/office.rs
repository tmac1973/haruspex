//! The office writers live in `haruspex_services::host_tools::office`; this
//! builds their host from the app's handle, with the builder script from the
//! app's bundled frontend.

pub use haruspex_services::host_tools::office::*;

use std::path::PathBuf;
use std::sync::OnceLock;
use tauri::Manager;

/// The app's cache folder and builder script, for the office writers.
pub fn office_host(app: &tauri::AppHandle) -> OfficeHost {
    let handle = app.clone();
    OfficeHost {
        cache_dir: app
            .path()
            .app_cache_dir()
            .map_err(|e| format!("Failed to resolve the cache dir: {e}")),
        script: std::sync::Arc::new(move || script_path(&handle)),
    }
}

/// The builder, from the app's built frontend, put where Node can run it;
/// in a dev build from `static/helpers/`, which `npm run dev` rebuilds.
/// Written once a run, into the cache folder.
fn script_path(app: &tauri::AppHandle) -> Option<PathBuf> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| {
        if cfg!(debug_assertions) {
            let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../static/helpers")
                .join(SCRIPT);
            if dev.is_file() {
                return Some(dev);
            }
        }
        let bytes = app
            .asset_resolver()
            .get(format!("/helpers/{SCRIPT}"))?
            .bytes;
        let dir = app.path().app_cache_dir().ok()?.join("office-builder");
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join(SCRIPT);
        if std::fs::read(&path).ok().as_deref() != Some(bytes.as_slice()) {
            std::fs::write(&path, &bytes).ok()?;
        }
        Some(path)
    })
    .clone()
}
