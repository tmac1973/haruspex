//! `haruspex_services::fs_tools::docx`, with its Tauri commands.

#[tauri::command]
pub async fn fs_read_docx(workdir: String, rel_path: String) -> Result<String, String> {
    haruspex_services::fs_tools::docx::fs_read_docx(workdir, rel_path).await
}
