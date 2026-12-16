//! The app's own folders, with one error wording for each.

use std::path::PathBuf;
use tauri::{Manager, Runtime};

/// The app's data folder.
pub fn data_dir<R: Runtime>(app: &impl Manager<R>) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map_err(|e| format!("No app data folder: {e}"))
}
