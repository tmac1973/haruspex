//! `haruspex_services::toolchest`, with its Tauri commands.

pub use haruspex_services::toolchest::*;
use tauri::ipc::Response;

use crate::comfy::{ComfyCall, ComfyError};

/// A call whose answer is JSON (or text, or nothing). Cancelled with
/// `comfy_cancel`, whose table these calls share.
#[tauri::command]
pub async fn toolchest_json(call: ComfyCall) -> Result<serde_json::Value, ComfyError> {
    haruspex_services::toolchest::toolchest_json(call).await
}

/// A call whose answer is bytes: a finished job's image.
#[tauri::command]
pub async fn toolchest_bytes(call: ComfyCall) -> Result<Response, ComfyError> {
    crate::comfy::bytes_from(call, TOOLCHEST).await
}

/// A multipart POST with songs or pictures. Music jobs take the body in a
/// `request` part, and a FLAC or OGG song is made a WAV first; `/v1/images/edits`
/// (with `fields`) takes each field as a text part of its own, beside
/// `image[]` and `mask`.
#[tauri::command]
pub async fn toolchest_upload(
    app: tauri::AppHandle,
    db: tauri::State<'_, crate::db::InstanceDb>,
    call: ComfyCall,
    files: Vec<crate::comfy::UploadFile>,
    fields: Option<bool>,
) -> Result<serde_json::Value, ComfyError> {
    let parts = crate::comfy::resolve_app_uploads(&app, files)?;
    let tools = haruspex_services::host_tools::media::job_media::video_overrides(&db);
    let parts = toolchest_readable(&call.path, parts, &tools).await?;
    let shape = if fields == Some(true) {
        crate::comfy::FormShape::Fields
    } else {
        crate::comfy::FormShape::RequestPart
    };
    crate::comfy::upload_json(call, TOOLCHEST, parts, shape).await
}
