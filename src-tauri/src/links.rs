//! The URL and folder opener lives in `haruspex-services` (see its `links`
//! module). This module re-exports it and adds the window's commands.

pub use haruspex_services::links::*;

/// Open an http(s) address in the user's browser.
#[tauri::command]
pub async fn open_url(url: String) -> Result<(), String> {
    haruspex_services::links::open_url(url).await
}

/// Open an existing folder in the system file manager.
#[tauri::command]
pub async fn folder_open(path: String) -> Result<(), String> {
    haruspex_services::links::folder_open(path).await
}
