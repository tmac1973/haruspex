//! `haruspex_services::fs_tools::document_write`, with its Tauri commands:
//! the document arrives as the raw body, as a deck does (`pptx.rs`), since a
//! document with photos is too much for a JSON number array.

pub use haruspex_services::fs_tools::document_write::*;

use crate::ipc_util::header;

/// Write a built document of format `ext`: the file is the raw body, and the
/// folder, path and overwrite choice are `x-workdir`, `x-rel-path` and
/// `x-overwrite`.
async fn write_built(request: tauri::ipc::Request<'_>, ext: &str) -> Result<(), String> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("The document must be sent as raw bytes.".into());
    };
    let workdir = header(&request, "x-workdir")?;
    let rel_path = header(&request, "x-rel-path")?;
    let overwrite = header(&request, "x-overwrite").ok().map(|v| v == "true");
    write_document(ext, &workdir, &rel_path, bytes, overwrite).await
}

#[tauri::command]
pub async fn fs_write_pdf(request: tauri::ipc::Request<'_>) -> Result<(), String> {
    write_built(request, "pdf").await
}

#[tauri::command]
pub async fn fs_write_docx(request: tauri::ipc::Request<'_>) -> Result<(), String> {
    write_built(request, "docx").await
}

#[tauri::command]
pub async fn fs_write_odt(request: tauri::ipc::Request<'_>) -> Result<(), String> {
    write_built(request, "odt").await
}
