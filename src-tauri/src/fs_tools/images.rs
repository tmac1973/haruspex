//! `haruspex_services::fs_tools::images`, with its Tauri commands.

pub use haruspex_services::fs_tools::images::*;

#[tauri::command]
pub async fn fs_read_image(workdir: String, rel_path: String) -> Result<String, String> {
    haruspex_services::fs_tools::images::fs_read_image(workdir, rel_path).await
}

#[tauri::command]
pub async fn read_dropped_image(path: String) -> Result<String, String> {
    haruspex_services::fs_tools::images::read_dropped_image(path).await
}
