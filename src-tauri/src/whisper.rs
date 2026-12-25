//! whisper-server lives in `haruspex_services::whisper`; this adds the video
//! tools' commands. Voice input's are in [`crate::stt`].

pub use haruspex_services::whisper::*;

// Tauri commands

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
