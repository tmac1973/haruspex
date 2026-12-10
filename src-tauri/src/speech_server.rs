//! `haruspex_services::speech_server`, with its Tauri commands.

pub use haruspex_services::speech_server::*;
use tauri::AppHandle;

pub use crate::audio::wav_seconds;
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
    if base_url.trim().is_empty() {
        return Err("No speech server is set — Settings → Audio → Speech engine.".into());
    }
    let reference = match voice.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        None => None,
        Some(name) => {
            let root = crate::voices::root(&app)?;
            let saved = crate::voices::find(&root, name).ok_or_else(|| {
                let names: Vec<String> = crate::voices::list(&root)
                    .into_iter()
                    .map(|v| v.name)
                    .collect();
                if names.is_empty() {
                    format!("There is no saved voice called {name}; none are saved yet (Settings → Audio → Saved voices).")
                } else {
                    format!(
                        "There is no saved voice called {name}. Saved: {}.",
                        names.join(", ")
                    )
                }
            })?;
            let wav = std::fs::read(crate::voices::reference_path(&root, &saved.id)?)
                .map_err(|e| format!("Can't read the voice {}: {e}", saved.name))?;
            Some((wav, saved.ref_text))
        }
    };
    let req = TtsRequest {
        model: model.trim().to_string(),
        text,
        reference,
        seed,
        temperature,
    };
    let take = synthesize(&base_url, api_key.as_deref(), &req).await?;
    let seconds = wav_seconds(&take.wav);
    let dir = crate::audio_cache::cache_dir(&app)?;
    let temp = dir.join(crate::audio_cache::commands::temp_name());
    std::fs::write(&temp, &take.wav).map_err(|e| format!("Can't keep the audio: {e}"))?;
    let stored = crate::audio_cache::commands::store_file(
        &db,
        &dir,
        &temp,
        "audio/wav",
        title,
        Some((seconds * 1000.0).round() as i64),
        conversation_id.as_deref(),
        code_session_id.as_deref(),
    )
    .await?;
    Ok(ServerSpeech {
        hash: stored.hash,
        mime: stored.mime,
        bytes: stored.bytes,
        seconds,
        note: take.note,
    })
}

#[tauri::command]
pub async fn speech_server_models(
    base_url: String,
    api_key: Option<String>,
) -> Result<Vec<String>, String> {
    haruspex_services::speech_server::speech_server_models(base_url, api_key).await
}
