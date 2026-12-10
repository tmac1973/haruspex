//! `haruspex_services::fs_tools::pdf_read`, with its Tauri commands.

pub use haruspex_services::fs_tools::pdf_read::*;

#[tauri::command]
pub async fn fs_read_pdf(workdir: String, rel_path: String) -> Result<String, String> {
    haruspex_services::fs_tools::pdf_read::fs_read_pdf(workdir, rel_path).await
}

#[tauri::command]
pub async fn fs_read_pdf_bytes(workdir: String, rel_path: String) -> Result<String, String> {
    haruspex_services::fs_tools::pdf_read::fs_read_pdf_bytes(workdir, rel_path).await
}
