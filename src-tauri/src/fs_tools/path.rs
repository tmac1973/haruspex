//! `haruspex_services::fs_tools::path`, with its Tauri commands.

pub use haruspex_services::fs_tools::path::*;

#[tauri::command]
pub async fn fs_list_dir(workdir: String, rel_path: String) -> Result<DirListing, String> {
    haruspex_services::fs_tools::path::fs_list_dir(workdir, rel_path).await
}

#[tauri::command]
pub async fn fs_path_exists(workdir: String, rel_path: String) -> Result<bool, String> {
    haruspex_services::fs_tools::path::fs_path_exists(workdir, rel_path).await
}

#[tauri::command]
pub async fn fs_find_available_path(workdir: String, rel_path: String) -> Result<String, String> {
    haruspex_services::fs_tools::path::fs_find_available_path(workdir, rel_path).await
}
