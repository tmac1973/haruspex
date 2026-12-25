//! Voice input's speech to text lives in `haruspex_services::stt`; this adds
//! the commands, for this computer's microphone.

pub use haruspex_services::stt::*;

use tauri::{AppHandle, Manager};

use crate::db::InstanceDb;
use crate::models::ModelManager;
use haruspex_services::owner::host_rpc::stored_proxy;

/// Hold what hears this computer's microphone.
pub(crate) async fn lease(
    app: &AppHandle,
    model: SpeechModel,
    language: String,
) -> Result<SpeechLease, String> {
    let models = app.state::<ModelManager>();
    let proxy = stored_proxy(&app.state::<InstanceDb>());
    models.set_proxy(proxy).await;
    let host = SpeechHost {
        transcriber: &crate::video::transcriber(app),
        models: &models,
        progress: &crate::models::progress(app),
    };
    let wants = Wants {
        model,
        language,
        mic: Mic::Here,
    };
    app.state::<SpeechToText>().lease(&host, wants).await
}

/// Start what Settings → Audio → Speech model names, downloading it the first
/// time, so it is up when the recording ends. Answers with why whisper hears
/// in its place, when it does.
#[tauri::command]
pub async fn speech_to_text_ready(
    app: AppHandle,
    model: SpeechModel,
    language: String,
) -> Result<Option<String>, String> {
    Ok(lease(&app, model, language).await?.notice().await)
}

/// What a recording (`stop_recording`'s WAV) says.
#[tauri::command]
pub async fn speech_to_text_transcribe(
    app: AppHandle,
    audio: Vec<u8>,
    model: SpeechModel,
    language: String,
) -> Result<Heard, String> {
    lease(&app, model, language).await?.transcribe(audio).await
}

/// The log of the server voice input used last.
#[tauri::command]
pub async fn speech_to_text_logs(app: AppHandle) -> Vec<String> {
    let stt = app.state::<SpeechToText>();
    stt.logs(&crate::video::transcriber(&app)).await
}

#[tauri::command]
pub async fn speech_to_text_clear_logs(app: AppHandle) {
    let stt = app.state::<SpeechToText>();
    stt.clear_logs(&crate::video::transcriber(&app)).await;
}
