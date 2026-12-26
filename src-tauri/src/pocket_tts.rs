//! Pocket TTS, which speaks conversations, lives in
//! `haruspex_services::pocket_tts`; this adds the commands.

pub use haruspex_services::pocket_tts::*;

use std::path::Path;
use tauri::{AppHandle, Manager, State};

use crate::db::InstanceDb;
use crate::models::ModelManager;
use crate::voices::voices_dir;
use haruspex_services::owner::host_rpc::stored_proxy;

/// The models, with their downloads going through Settings → Network's proxy.
async fn models(app: &AppHandle) -> State<'_, ModelManager> {
    let models = app.state::<ModelManager>();
    let proxy = stored_proxy(&app.state::<InstanceDb>());
    models.set_proxy(proxy).await;
    models
}

/// What Settings → Audio → Conversation voice can offer.
#[tauri::command]
pub fn pocket_tts_status(
    app: AppHandle,
    models: State<'_, ModelManager>,
) -> Result<PocketStatus, String> {
    Ok(status(models.models_dir(), &voices_dir(&app)?))
}

/// Get what Pocket TTS needs to speak as `voice` says, which is the setting's
/// value. False when Kokoro is to speak.
#[tauri::command]
pub async fn pocket_tts_download(app: AppHandle, voice: String) -> Result<bool, String> {
    let sink = crate::models::progress(&app);
    download(&*models(&app).await, &sink, &voices_dir(&app)?, &voice).await
}

/// Keep Kyutai's model that copies voices, which the user downloaded.
#[tauri::command]
pub async fn pocket_tts_cloning_model_add(
    models: State<'_, ModelManager>,
    path: String,
) -> Result<(), String> {
    add_cloning_model(models.models_dir(), Path::new(&path)).await
}

/// Copy saved voice `id`, so that conversations can speak in it.
#[tauri::command]
pub async fn pocket_tts_voice_copy(app: AppHandle, id: String) -> Result<(), String> {
    let sink = crate::models::progress(&app);
    let sidecars = crate::sidecar_util::sidecar_host(&app);
    copy_voice(
        &*models(&app).await,
        &sink,
        &sidecars,
        &voices_dir(&app)?,
        &id,
    )
    .await
}
