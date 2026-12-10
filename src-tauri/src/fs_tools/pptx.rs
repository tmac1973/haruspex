//! `haruspex_services::fs_tools::pptx`, with its Tauri command.

pub use haruspex_services::fs_tools::pptx::*;

use crate::ipc_util::header;

/// Write a built deck: the package is the raw body, and the folder, path and
/// overwrite choice are `x-workdir`, `x-rel-path` and `x-overwrite`.
#[tauri::command]
pub async fn fs_write_pptx(request: tauri::ipc::Request<'_>) -> Result<(), String> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("The deck must be sent as raw bytes.".into());
    };
    let workdir = header(&request, "x-workdir")?;
    let rel_path = header(&request, "x-rel-path")?;
    let overwrite = header(&request, "x-overwrite").ok().map(|v| v == "true");
    write_deck(&workdir, &rel_path, bytes, overwrite).await
}
