//! `haruspex_services::fs_tools::text`, with its Tauri commands.

use haruspex_services::fs_tools::fuzzy::EditResult;

#[tauri::command]
pub async fn fs_read_text(
    workdir: String,
    rel_path: String,
    offset: Option<u32>,
    limit: Option<u32>,
) -> Result<String, String> {
    haruspex_services::fs_tools::text::fs_read_text(workdir, rel_path, offset, limit).await
}

#[tauri::command]
pub async fn fs_read_text_full(workdir: String, rel_path: String) -> Result<String, String> {
    haruspex_services::fs_tools::text::fs_read_text_full(workdir, rel_path).await
}

#[tauri::command]
pub async fn fs_write_text(
    workdir: String,
    rel_path: String,
    content: String,
    overwrite: Option<bool>,
) -> Result<(), String> {
    haruspex_services::fs_tools::text::fs_write_text(workdir, rel_path, content, overwrite).await
}

#[tauri::command]
pub async fn fs_edit_text(
    workdir: String,
    rel_path: String,
    old_str: String,
    new_str: String,
) -> Result<EditResult, String> {
    haruspex_services::fs_tools::text::fs_edit_text(workdir, rel_path, old_str, new_str).await
}
