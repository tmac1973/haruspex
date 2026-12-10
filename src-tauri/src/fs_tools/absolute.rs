//! `haruspex_services::fs_tools::absolute`, with its Tauri commands.

pub use haruspex_services::fs_tools::absolute::*;
use haruspex_services::fs_tools::fuzzy::EditResult;
use haruspex_services::fs_tools::path::DirListing;

#[tauri::command]
pub async fn fs_read_text_absolute(
    path: String,
    offset: Option<u32>,
    limit: Option<u32>,
    wsl_distro: Option<String>,
) -> Result<String, String> {
    haruspex_services::fs_tools::absolute::fs_read_text_absolute(path, offset, limit, wsl_distro)
        .await
}

#[tauri::command]
pub async fn fs_list_dir_absolute(
    path: String,
    wsl_distro: Option<String>,
) -> Result<DirListing, String> {
    haruspex_services::fs_tools::absolute::fs_list_dir_absolute(path, wsl_distro).await
}

#[tauri::command]
pub async fn fs_read_pdf_absolute(
    path: String,
    wsl_distro: Option<String>,
) -> Result<String, String> {
    haruspex_services::fs_tools::absolute::fs_read_pdf_absolute(path, wsl_distro).await
}

#[tauri::command]
pub async fn fs_write_text_absolute(
    path: String,
    content: String,
    overwrite: Option<bool>,
    wsl_distro: Option<String>,
) -> Result<(), String> {
    haruspex_services::fs_tools::absolute::fs_write_text_absolute(
        path, content, overwrite, wsl_distro,
    )
    .await
}

#[tauri::command]
pub async fn fs_read_bytes_absolute(
    path: String,
    wsl_distro: Option<String>,
) -> Result<Vec<u8>, String> {
    haruspex_services::fs_tools::absolute::fs_read_bytes_absolute(path, wsl_distro).await
}

#[tauri::command]
pub async fn fs_edit_text_absolute(
    path: String,
    old_str: String,
    new_str: String,
    wsl_distro: Option<String>,
) -> Result<EditResult, String> {
    haruspex_services::fs_tools::absolute::fs_edit_text_absolute(path, old_str, new_str, wsl_distro)
        .await
}

/// Refuses Haruspex's own data directory; see
/// [`haruspex_services::fs_tools::absolute::fs_write_bytes_absolute`].
#[tauri::command]
pub async fn fs_write_bytes_absolute(
    app: tauri::AppHandle,
    path: String,
    bytes: Vec<u8>,
    overwrite: Option<bool>,
    wsl_distro: Option<String>,
    dry_run: Option<bool>,
) -> Result<(), String> {
    use tauri::Manager;
    haruspex_services::fs_tools::absolute::fs_write_bytes_absolute(
        app.path().app_data_dir().ok(),
        path,
        bytes,
        overwrite,
        wsl_distro,
        dry_run,
    )
    .await
}
