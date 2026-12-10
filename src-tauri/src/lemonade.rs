//! `haruspex_services::lemonade`, with its Tauri commands.

pub use haruspex_services::lemonade::*;

use crate::comfy::{ComfyCall, ComfyError};
use crate::proxy::ProxyConfig;

/// A call whose answer is JSON (or text, or nothing). Cancelled with
/// `comfy_cancel`, whose table these calls share.
#[tauri::command]
pub async fn lemonade_json(call: ComfyCall) -> Result<serde_json::Value, ComfyError> {
    haruspex_services::lemonade::lemonade_json(call).await
}

/// `POST /api/v1/images/edits`: the form's fields as text parts, beside the
/// `image[]` pictures, read from the image cache here when named by hash.
#[tauri::command]
pub async fn lemonade_upload(
    app: tauri::AppHandle,
    db: tauri::State<'_, crate::db::Database>,
    call: ComfyCall,
    files: Vec<crate::comfy::UploadFile>,
) -> Result<serde_json::Value, ComfyError> {
    let parts = crate::comfy::resolve_app_uploads(&app, &db, files)?;
    crate::comfy::upload_json(call, LEMONADE, parts, crate::comfy::FormShape::Fields).await
}

/// The models Lemonade can be given: the bundled engine's catalogue.
#[tauri::command]
pub fn lemonade_catalogue() -> Vec<LemonadeModel> {
    haruspex_services::lemonade::lemonade_catalogue()
}

/// The `sdcpp_args` to save on an entry once it is pulled. `storage` is the
/// server's model storage directory, which the tokenizer's and vision
/// weights' paths are under.
#[tauri::command]
pub async fn lemonade_sdcpp_args(
    id: String,
    storage: String,
    proxy: Option<ProxyConfig>,
) -> Result<String, String> {
    haruspex_services::lemonade::lemonade_sdcpp_args(id, storage, proxy).await
}
