//! Files staged for an email live in `haruspex-services` (see its
//! `email::parts`). This module re-exports them and adds the window's
//! commands.

pub use haruspex_services::email::parts::*;

/// Stage a file the window sends as raw bytes, with its name and MIME type
/// in the `x-name` and `x-mime` headers.
#[tauri::command]
pub fn email_part_stage(request: tauri::ipc::Request<'_>) -> Result<String, String> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("A file must be sent as raw bytes.".into());
    };
    let name = crate::ipc_util::header(&request, "x-name")?;
    let mime = crate::ipc_util::header(&request, "x-mime")?;
    stage(None, &name, &mime, bytes.clone())
}

/// Forget staged files: a draft was discarded.
#[tauri::command]
pub fn email_part_drop(ids: Vec<String>) {
    drop_ids(None, &ids);
}
