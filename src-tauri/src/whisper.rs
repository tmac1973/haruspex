//! whisper-server lives in `haruspex_services::whisper`; this adds the
//! commands.

pub use haruspex_services::whisper::*;

use crate::sidecar_util::sidecar_host;
use tauri::AppHandle;

// Tauri commands

#[tauri::command]
pub async fn start_whisper(
    app: AppHandle,
    state: tauri::State<'_, WhisperServer>,
    model_path: String,
    vad_model_path: Option<String>,
) -> Result<(), String> {
    state
        .start(&sidecar_host(&app), &model_path, vad_model_path.as_deref())
        .await
}

#[tauri::command]
pub async fn get_whisper_status(
    state: tauri::State<'_, WhisperServer>,
) -> Result<WhisperStatus, ()> {
    Ok(state.get_status().await)
}

#[tauri::command]
pub async fn get_whisper_logs(state: tauri::State<'_, WhisperServer>) -> Result<Vec<String>, ()> {
    Ok(state.get_logs().await)
}

#[tauri::command]
pub async fn clear_whisper_logs(state: tauri::State<'_, WhisperServer>) -> Result<(), ()> {
    state.clear_logs().await;
    Ok(())
}

/// The video tools' whisper-server log, for its own log viewer tab.
#[tauri::command]
pub async fn whisper_video_logs(state: tauri::State<'_, VideoWhisper>) -> Result<Vec<String>, ()> {
    Ok(state.0.get_logs().await)
}

#[tauri::command]
pub async fn whisper_video_clear_logs(state: tauri::State<'_, VideoWhisper>) -> Result<(), ()> {
    state.0.clear_logs().await;
    Ok(())
}

#[tauri::command]
pub async fn transcribe_audio(
    state: tauri::State<'_, WhisperServer>,
    audio: Vec<u8>,
) -> Result<String, String> {
    state.transcribe(audio).await
}

/// Delete large-v3-turbo, stopping the video whisper-server first.
#[tauri::command]
pub async fn whisper_video_model_delete(
    state: tauri::State<'_, crate::models::ModelManager>,
    video: tauri::State<'_, VideoWhisper>,
) -> Result<(), String> {
    let _ = video.0.stop().await;
    let path = state
        .models_dir()
        .join("whisper")
        .join(crate::models::WHISPER_VIDEO_MODEL);
    match tokio::fs::remove_file(&path).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Failed to delete the transcription model: {e}")),
    }
}
