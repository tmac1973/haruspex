//! Saved voices live in `haruspex_services::voices`; this adds their Tauri
//! commands and the app's voices folder.

pub use haruspex_services::voices::*;

use crate::video::binaries::BinaryOverrides;
use std::path::PathBuf;

pub(crate) fn voices_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    use tauri::Manager;
    app.path()
        .app_data_dir()
        .map(|d| voices_dir_in(&d))
        .map_err(|e| format!("No app data folder: {e}"))
}

#[tauri::command]
pub fn voices_list(app: tauri::AppHandle) -> Result<Vec<SavedVoice>, String> {
    Ok(list(&voices_dir(&app)?))
}

/// Save a voice from a sound or video file the user picked.
#[tauri::command]
pub async fn voice_add_file(
    app: tauri::AppHandle,
    path: String,
    name: String,
    consent: bool,
    overrides: BinaryOverrides,
) -> Result<SavedVoice, String> {
    let root = voices_dir(&app)?;
    let transcriber = crate::video::transcriber(&app);
    add_file(&transcriber, &root, path, name, consent, overrides).await
}

/// Save a voice from `from_secs`–`to_secs` of a file in the working folder.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn voice_add_clip(
    app: tauri::AppHandle,
    working_dir: String,
    path: String,
    from_secs: f64,
    to_secs: f64,
    name: String,
    consent: bool,
    overrides: BinaryOverrides,
) -> Result<SavedVoice, String> {
    let root = voices_dir(&app)?;
    let transcriber = crate::video::transcriber(&app);
    add_clip(
        &transcriber,
        &root,
        working_dir,
        path,
        from_secs,
        to_secs,
        name,
        consent,
        overrides,
    )
    .await
}

/// Correct what the reference clip says.
#[tauri::command]
pub fn voice_set_ref_text(
    app: tauri::AppHandle,
    id: String,
    ref_text: String,
) -> Result<SavedVoice, String> {
    set_ref_text(&voices_dir(&app)?, &id, &ref_text)
}

#[tauri::command]
pub fn voice_delete(app: tauri::AppHandle, id: String) -> Result<(), String> {
    delete(&voices_dir(&app)?, &id)
}

/// The reference clip's WAV, to play in Settings.
#[tauri::command]
pub fn voice_read_bytes(app: tauri::AppHandle, id: String) -> Result<tauri::ipc::Response, String> {
    let path = reference_path(&voices_dir(&app)?, &id)?;
    std::fs::read(path)
        .map(tauri::ipc::Response::new)
        .map_err(|_| format!("No saved voice {id}."))
}

/// The voices folder, for `speech_server.rs`.
pub fn root(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    voices_dir(app)
}
