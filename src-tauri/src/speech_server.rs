//! `haruspex_services::speech_server`, with its Tauri commands.

pub use haruspex_services::speech_server::*;
use tauri::AppHandle;

use crate::db::Database;

/// Speak `text` on a llama.cpp `/tts` server, in the saved voice `voice`
/// (its name or id) when given, into the audio cache.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn speech_server_synthesize(
    app: AppHandle,
    db: tauri::State<'_, Database>,
    base_url: String,
    api_key: Option<String>,
    model: String,
    text: String,
    voice: Option<String>,
    seed: Option<u64>,
    temperature: Option<f32>,
    title: Option<String>,
    conversation_id: Option<String>,
    code_session_id: Option<String>,
) -> Result<ServerSpeech, String> {
    use tauri::Manager;
    let data = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data dir: {}", e));
    synthesize_to_cache(
        data.as_deref().map_err(Clone::clone),
        &db,
        base_url,
        api_key,
        model,
        text,
        voice,
        seed,
        temperature,
        title,
        conversation_id,
        code_session_id,
    )
    .await
}

#[tauri::command]
pub async fn speech_server_models(
    base_url: String,
    api_key: Option<String>,
) -> Result<Vec<String>, String> {
    haruspex_services::speech_server::speech_server_models(base_url, api_key).await
}
