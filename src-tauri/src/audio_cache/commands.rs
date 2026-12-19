//! `haruspex_services::audio_cache::store`, with its Tauri commands.

pub use haruspex_services::audio_cache::store::*;
use tauri::{AppHandle, State};

use super::sweep_orphans;
use super::{cache_dir, clear_unlinked};
use crate::db::{AudioCredit, AudioJob, AudioRow, UserDb};
use std::path::Path;

/// Download `url` into the cache and link it to the chat or Code session
/// that made it.
///
/// `api_key`, when not empty, goes as a Bearer token: the server that made
/// the audio is usually the one serving it. The type comes from the
/// response's `Content-Type`, else `mime_hint`, and must be an audio type
/// the cache stores. `credit`, when the model asks for one, is kept with the
/// song for its players (`audio_credit`). `score_url`, for a model that
/// writes one (ACE Music), is the job's ABC score, kept with the song for a
/// later cover (`audio_score`). `job`, for a model whose jobs a retake
/// starts from, is the job the song came from (`audio_job`).
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn audio_store_url(
    app: AppHandle,
    db: State<'_, UserDb>,
    url: String,
    api_key: Option<String>,
    mime_hint: Option<String>,
    title: Option<String>,
    conversation_id: Option<String>,
    code_session_id: Option<String>,
    credit: Option<AudioCredit>,
    score_url: Option<String>,
    job: Option<SongJob>,
) -> Result<StoredAudio, String> {
    let dir = cache_dir(&app)?;
    let stored = store_url_in(
        &db,
        &dir,
        &url,
        api_key.as_deref().unwrap_or(""),
        mime_hint.as_deref(),
        title,
        conversation_id.as_deref(),
        code_session_id.as_deref(),
    )
    .await?;
    if let Some(credit) = credit {
        if let Err(e) = db.set_audio_credit(&stored.hash, &credit) {
            log::warn!("{e}");
        }
    }
    if let Some(score_url) = score_url.filter(|u| !u.trim().is_empty()) {
        let key = api_key.as_deref().unwrap_or("");
        keep_score(&db, &stored.hash, &score_url, key).await;
    }
    if let Some(job) = job {
        if let Err(e) = db.set_audio_job(&stored.hash, &job.server, &job.model, &job.id) {
            log::warn!("{e}");
        }
    }
    Ok(stored)
}

/// The server job a song came from, as `audio_store_url` takes it.
#[derive(serde::Deserialize)]
pub struct SongJob {
    server: String,
    model: String,
    id: String,
}

/// The server job a song came from, while a retake can start from it.
#[tauri::command]
pub async fn audio_job(db: State<'_, UserDb>, hash: String) -> Result<Option<AudioJob>, String> {
    db.audio_job(&hash)
}

/// The ABC score kept with a song, if its model wrote one.
#[tauri::command]
pub async fn audio_score(db: State<'_, UserDb>, hash: String) -> Result<Option<String>, String> {
    db.audio_score(&hash)
}

/// The credit a song is shown with, if its model asked for one.
#[tauri::command]
pub async fn audio_credit(
    db: State<'_, UserDb>,
    hash: String,
) -> Result<Option<AudioCredit>, String> {
    db.audio_credit(&hash)
}

/// Keep a song the webview already holds: a file from the working folder that
/// a background music task works on, so its spec can name it by hash, or a
/// clip downloaded from OpenRouter. The bytes are the raw body; `x-mime` is
/// required, `x-title` (percent-encoded) names it, and `x-conversation-id` or
/// `x-code-session-id` links it.
#[tauri::command]
pub async fn audio_store_bytes(
    app: AppHandle,
    db: State<'_, UserDb>,
    request: tauri::ipc::Request<'_>,
) -> Result<StoredAudio, String> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("The song must be sent as raw bytes.".into());
    };
    let header = |name: &str| request.headers().get(name).and_then(|v| v.to_str().ok());
    let mime = header("x-mime").ok_or("No x-mime was given.")?;
    let title = header("x-title").and_then(decode_title);
    store_bytes_titled(
        &db,
        &cache_dir(&app)?,
        bytes,
        mime,
        title,
        header("x-conversation-id"),
        header("x-code-session-id"),
    )
}

/// The audio a chat's or Code session's messages show by hash, linked to it
/// so the sweep keeps it. Unknown and malformed hashes are skipped.
#[tauri::command]
pub async fn audio_rehydrate(
    db: State<'_, UserDb>,
    hashes: Vec<String>,
    conversation_id: Option<String>,
    code_session_id: Option<String>,
) -> Result<Vec<AudioRow>, String> {
    haruspex_services::audio_cache::store::audio_rehydrate(
        &db,
        hashes,
        conversation_id,
        code_session_id,
    )
    .await
}

/// One cached file's bytes, for writing a song into a project
/// (`generate_music` with a `path`). As a raw response, not a number array.
#[tauri::command]
pub async fn audio_read_bytes(
    app: AppHandle,
    db: State<'_, UserDb>,
    hash: String,
) -> Result<tauri::ipc::Response, String> {
    read_bytes(&db, &cache_dir(&app)?, &hash).map(tauri::ipc::Response::new)
}

/// Copy a cached file into the working folder at `rel_path`, making its
/// folder, replacing a file there: a job keeping the clips it made. The path
/// is checked to stay inside the working folder.
#[tauri::command]
pub async fn audio_save_in_folder(
    app: AppHandle,
    db: State<'_, UserDb>,
    hash: String,
    workdir: String,
    rel_path: String,
) -> Result<(), String> {
    let to = crate::fs_tools::resolve_in_workdir(Path::new(&workdir), &rel_path)?;
    save_in_folder(&db, &cache_dir(&app)?, &hash, &to)
}

/// Copy a cached song to `path`, the file the user chose in a save dialog
/// (the player's Save as). The dialog asked about replacing a file already.
#[tauri::command]
pub async fn audio_save_as(
    app: AppHandle,
    db: State<'_, UserDb>,
    hash: String,
    path: String,
) -> Result<(), String> {
    save_as(&db, &cache_dir(&app)?, &hash, Path::new(&path))
}

/// Bytes the cache holds, linked or not.
#[tauri::command]
pub async fn audio_cache_size(db: State<'_, UserDb>) -> Result<i64, String> {
    haruspex_services::audio_cache::store::audio_cache_size(&db).await
}

/// Delete every unlinked file now. Linked audio stays.
#[tauri::command]
pub async fn audio_cache_clear(app: AppHandle, db: State<'_, UserDb>) -> Result<(), String> {
    clear_unlinked(&db, &cache_dir(&app)?)
}

/// The startup sweep, on demand.
#[tauri::command]
pub async fn audio_sweep(app: AppHandle, db: State<'_, UserDb>) -> Result<(), String> {
    sweep_orphans(&db, &cache_dir(&app)?, crate::time_util::now_ms())
}
