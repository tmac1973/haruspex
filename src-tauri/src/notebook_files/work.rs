//! Where the app keeps each notebook's scratch folder; the folders are
//! services' (`haruspex_services::notebook_files::work`).

use std::path::PathBuf;
use tauri::AppHandle;

pub use haruspex_services::notebook_files::work::*;

pub fn root(app: &AppHandle) -> Result<PathBuf, String> {
    root_in(&crate::app_paths::data_dir(app)?)
}
