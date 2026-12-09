//! Notebook export and import: writing an exported file where the Save
//! dialog chose, and reading a spreadsheet's sheets for import. Only paths
//! from those dialogs reach these.

use crate::ipc_util::header;
pub use haruspex_services::notebook_files::{read_sheets, ImportedSheet};
use std::path::PathBuf;

/// The largest export written (a notebook with its files, zipped).
const MAX_EXPORT_BYTES: usize = 500 * 1_048_576;

/// Write an export (the raw body) to `x-path`, the file the Save dialog
/// chose (which already asked about replacing one).
#[tauri::command]
pub async fn notebook_export_bytes(request: tauri::ipc::Request<'_>) -> Result<(), String> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("The export must be sent as raw bytes.".into());
    };
    if bytes.len() > MAX_EXPORT_BYTES {
        return Err("The export is too large to write.".into());
    }
    let path = PathBuf::from(header(&request, "x-path")?);
    if !path.is_absolute() {
        return Err("Export needs a full path.".into());
    }
    let bytes = bytes.clone();
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::write(&path, &bytes)
            .map_err(|e| format!("Could not write {}: {e}", path.display()))
    })
    .await
    .map_err(|e| format!("export task panicked: {e}"))?
}

/// The text of a Markdown or CSV file the Open dialog chose, for import.
#[tauri::command]
pub async fn notebook_import_text(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = std::path::Path::new(&path);
        let size = std::fs::metadata(p)
            .map_err(|e| format!("Can't read {path}: {e}"))?
            .len();
        if size > 20 * 1_048_576 {
            return Err("That file is too large to import (over 20 MB).".into());
        }
        let bytes = std::fs::read(p).map_err(|e| format!("Can't read {path}: {e}"))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    })
    .await
    .map_err(|e| format!("import task panicked: {e}"))?
}

/// The sheets of a spreadsheet the Open dialog chose, for import.
#[tauri::command]
pub async fn notebook_import_xlsx(path: String) -> Result<Vec<ImportedSheet>, String> {
    tauri::async_runtime::spawn_blocking(move || read_sheets(std::path::Path::new(&path)))
        .await
        .map_err(|e| format!("import task panicked: {e}"))?
}
