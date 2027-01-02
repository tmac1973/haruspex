//! `haruspex_services::fs_tools::bytes`, with its Tauri commands.

#[tauri::command]
pub async fn fs_read_bytes(workdir: String, rel_path: String) -> Result<Vec<u8>, String> {
    haruspex_services::fs_tools::bytes::fs_read_bytes(workdir, rel_path).await
}

#[tauri::command]
pub async fn fs_picture_base64(workdir: String, rel_path: String) -> Result<String, String> {
    haruspex_services::fs_tools::bytes::fs_picture_base64(workdir, rel_path).await
}

#[tauri::command]
pub async fn fs_write_bytes(
    workdir: String,
    rel_path: String,
    bytes: Vec<u8>,
    overwrite: Option<bool>,
    dry_run: Option<bool>,
) -> Result<(), String> {
    haruspex_services::fs_tools::bytes::fs_write_bytes(workdir, rel_path, bytes, overwrite, dry_run)
        .await
}

#[tauri::command]
pub async fn fs_move_in_workdir(
    workdir: String,
    from_rel: String,
    to_rel: String,
) -> Result<(), String> {
    haruspex_services::fs_tools::bytes::fs_move_in_workdir(workdir, from_rel, to_rel).await
}
