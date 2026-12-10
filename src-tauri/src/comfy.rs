//! `haruspex_services::comfy`, with its Tauri commands.

pub use haruspex_services::comfy::*;
use tauri::ipc::{Channel, Response};

/// A call whose answer is JSON (or text, or nothing).
#[tauri::command]
pub async fn comfy_json(call: ComfyCall) -> Result<serde_json::Value, ComfyError> {
    haruspex_services::comfy::comfy_json(call).await
}

/// A call whose answer is bytes: `/view`.
#[tauri::command]
pub async fn comfy_bytes(call: ComfyCall) -> Result<Response, ComfyError> {
    haruspex_services::comfy::comfy_bytes(call)
        .await
        .map(Response::new)
}

/// `POST /upload/image`: a picture into ComfyUI's input folder, for an edit's
/// `LoadImage`. A cached picture is read here by hash; the body's fields
/// (`overwrite`) go as text parts beside the `image` file.
#[tauri::command]
pub async fn comfy_upload(
    app: tauri::AppHandle,
    db: tauri::State<'_, crate::db::Database>,
    call: ComfyCall,
    files: Vec<UploadFile>,
) -> Result<serde_json::Value, ComfyError> {
    let parts = resolve_app_uploads(&app, &db, files)?;
    upload_json(call, COMFYUI, parts, FormShape::Fields).await
}

/// Stop a call or close a socket. Unknown ids are ignored: it already ended.
/// Any image server's: the ids share one table.
#[tauri::command]
pub fn comfy_cancel(id: String) {
    haruspex_services::comfy::comfy_cancel(id)
}

/// The ComfyUI call log, oldest first, redacted against known secrets.
#[tauri::command]
pub async fn comfy_logs() -> Vec<String> {
    haruspex_services::comfy::comfy_logs().await
}

#[tauri::command]
pub async fn comfy_clear_logs() {
    haruspex_services::comfy::comfy_clear_logs().await
}

/// [`resolve_uploads`] with the app's own cache folders: what every upload
/// command does first.
pub(crate) fn resolve_app_uploads(
    app: &tauri::AppHandle,
    db: &crate::db::Database,
    files: Vec<UploadFile>,
) -> Result<Vec<FilePart>, ComfyError> {
    let invalid = |message| ComfyError::Invalid { message };
    resolve_uploads(
        db,
        &crate::audio_cache::cache_dir(app).map_err(invalid)?,
        &crate::image_cache::cache_dir(app).map_err(invalid)?,
        files,
    )
}

/// A call to `to` whose answer is bytes, such as a finished image.
pub(crate) async fn bytes_from(call: ComfyCall, to: ImageServer) -> Result<Response, ComfyError> {
    raw_from(call, to).await.map(Response::new)
}

/// Open the progress socket and forward its messages on `channel`; see
/// [`haruspex_services::comfy::comfy_subscribe`].
#[tauri::command]
pub async fn comfy_subscribe(
    base_url: String,
    api_key: String,
    client_id: String,
    id: String,
    channel: Channel<ComfySocketEvent>,
) -> Result<(), ComfyError> {
    haruspex_services::comfy::comfy_subscribe(base_url, api_key, client_id, id, move |ev| {
        channel.send(ev).is_ok()
    })
    .await
}
