//! `haruspex_services::ace`, with its Tauri commands.

pub use haruspex_services::ace::*;

use crate::comfy::{ComfyCall, ComfyError};

/// A call whose answer is JSON (or text, or nothing). Cancelled with
/// `comfy_cancel`, whose table these calls share.
#[tauri::command]
pub async fn ace_json(call: ComfyCall) -> Result<serde_json::Value, ComfyError> {
    haruspex_services::ace::ace_json(call).await
}

/// `POST /synth` with songs: multipart, the request in a `request` part and
/// the source and timbre reference in `audio` and `ref_audio` parts.
#[tauri::command]
pub async fn ace_upload(
    app: tauri::AppHandle,
    db: tauri::State<'_, crate::db::Database>,
    call: ComfyCall,
    files: Vec<crate::comfy::UploadFile>,
) -> Result<serde_json::Value, ComfyError> {
    let parts = crate::comfy::resolve_app_uploads(&app, &db, files)?;
    let tools = haruspex_services::host_tools::media::job_media::video_overrides(&db);
    let parts = haruspex_services::ace::ace_readable(parts, &tools).await?;
    crate::comfy::upload_json(
        call,
        ACE_SERVER,
        parts,
        crate::comfy::FormShape::RequestPart,
    )
    .await
}
