//! `check_3d` lives in `haruspex_services::host_tools::check3d`; this adds
//! the app's helper scripts and the main window's judge and tool channel.

pub use haruspex_services::host_tools::check3d::*;

pub mod window_judge;

use std::path::PathBuf;
use std::sync::Arc;

use haruspex_services::host_tools::check3d::server::HelperAssets;

/// [`HeadlessCheck3d`] on the app's helper scripts.
pub fn headless(app: tauri::AppHandle, db: haruspex_core::db::InstanceDb) -> HeadlessCheck3d {
    HeadlessCheck3d::new(Arc::new(AppAssets { app }), db)
}

/// The app's helper scripts: from the built frontend, or in a dev build from
/// `static/helpers/`, which `npm run dev` rebuilds (in dev, Tauri's asset
/// resolver reads `build/`, which may be old or missing).
struct AppAssets {
    app: tauri::AppHandle,
}

impl HelperAssets for AppAssets {
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        if cfg!(debug_assertions) {
            let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../static/helpers")
                .join(name);
            if let Ok(bytes) = std::fs::read(dev) {
                return Some(bytes);
            }
        }
        self.app
            .asset_resolver()
            .get(format!("/helpers/{name}"))
            .map(|asset| asset.bytes)
    }
}
