//! `haruspex_services::fs_tools::xlsx`, with its Tauri commands.

pub use haruspex_services::fs_tools::xlsx::*;

#[tauri::command]
pub async fn fs_write_xlsx(
    workdir: String,
    rel_path: String,
    sheets: Vec<XlsxSheet>,
    overwrite: Option<bool>,
) -> Result<(), String> {
    haruspex_services::fs_tools::xlsx::fs_write_xlsx(workdir, rel_path, sheets, overwrite).await
}

#[tauri::command]
pub async fn fs_write_ods(
    workdir: String,
    rel_path: String,
    sheets: Vec<XlsxSheet>,
    overwrite: Option<bool>,
) -> Result<(), String> {
    haruspex_services::fs_tools::xlsx::fs_write_ods(workdir, rel_path, sheets, overwrite).await
}

#[tauri::command]
pub async fn fs_read_xlsx(
    workdir: String,
    rel_path: String,
    sheet: Option<String>,
) -> Result<String, String> {
    haruspex_services::fs_tools::xlsx::fs_read_xlsx(workdir, rel_path, sheet).await
}
