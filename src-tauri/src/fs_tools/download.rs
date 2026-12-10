//! `haruspex_services::fs_tools::download`, with its Tauri commands.

#[tauri::command]
pub async fn fs_download_url(
    workdir: String,
    url: String,
    rel_path: String,
    overwrite: Option<bool>,
) -> Result<String, String> {
    haruspex_services::fs_tools::download::fs_download_url(workdir, url, rel_path, overwrite).await
}
