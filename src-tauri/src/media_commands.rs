//! `haruspex_services::media_files`, with its Tauri commands.

pub use haruspex_services::media_files::*;

use crate::audio_cache::commands::{store_bytes, store_dropped, StoredAudio};
use crate::audio_cache::{cache_dir, MAX_AUDIO_BYTES};
use crate::db::UserDb;
use crate::video::binaries::{self, BinaryOverrides, Tool};
use std::path::Path;
use tauri::{AppHandle, State};

/// Write a picture from the image cache into the working directory, by hash.
///
/// For a picture we made, which can be past `MAX_WRITE_BYTES` (an upscale is
/// 20 MB or more): that cap is for content a model writes, and this is bytes
/// the cache already holds, under the cache's own limit for generated
/// pictures. Read here, so a large picture never crosses the bridge.
#[tauri::command]
pub async fn fs_save_cached_image(
    app: AppHandle,
    db: State<'_, UserDb>,
    hash: String,
    workdir: String,
    rel_path: String,
    overwrite: Option<bool>,
) -> Result<(), String> {
    let dir = crate::image_cache::cache_dir(&app)?;
    save_cached_image_in(&db, &dir, &hash, &workdir, &rel_path, overwrite).await
}

/// Write a song, speech or video clip from the audio cache into the working
/// directory, by hash: [`fs_save_cached_image`] for the audio cache. A
/// five-second video is 25 MB, past `MAX_WRITE_BYTES`; the audio cache's own
/// per-file limit holds it instead.
#[tauri::command]
pub async fn fs_save_cached_audio(
    app: AppHandle,
    db: State<'_, UserDb>,
    hash: String,
    workdir: String,
    rel_path: String,
    overwrite: Option<bool>,
) -> Result<(), String> {
    let dir = cache_dir(&app)?;
    save_cached_audio_in(&db, &dir, &hash, &workdir, &rel_path, overwrite).await
}

/// Keep an audio file the user dropped on a composer, so a music tool can
/// name it by its `haruspex-audio://` URL. The path is read here, not in
/// the webview, and is not scoped to the working folder: the user chose the
/// file. The type comes from the extension. WMA, M4A, AAC and Opus, which
/// neither the webviews nor the music servers all read, are converted to
/// FLAC (MP3 when that is too large) with the ffmpeg the video tools find
/// (`overrides` are the paths in Settings → Video editing).
#[tauri::command]
pub async fn audio_store_dropped(
    app: AppHandle,
    db: State<'_, UserDb>,
    path: String,
    conversation_id: Option<String>,
    code_session_id: Option<String>,
    overrides: Option<BinaryOverrides>,
) -> Result<StoredAudio, String> {
    let dir = cache_dir(&app)?;
    let path = Path::new(&path);
    if !converts_on_drop(path) {
        return store_dropped(
            &db,
            &dir,
            path,
            conversation_id.as_deref(),
            code_session_id.as_deref(),
        );
    }
    let found = binaries::resolve(&overrides.unwrap_or_default()).await;
    let Some(ffmpeg) = found.get(Tool::Ffmpeg) else {
        return Err(
            "Converting this file needs ffmpeg, which was not found. See Settings → Video editing."
                .into(),
        );
    };
    let (bytes, mime) = convert_dropped(&ffmpeg.path, path, &dir, MAX_AUDIO_BYTES).await?;
    store_bytes(
        &db,
        &dir,
        &bytes,
        mime,
        conversation_id.as_deref(),
        code_session_id.as_deref(),
    )
}

/// A sound or video file in the working folder, kept in the audio cache and
/// linked to the chat or Code session: what `generate_video` sends as a
/// speaking clip's speech. A format the cache doesn't keep (`.m4a`, a
/// video's sound) is converted to WAV first.
#[tauri::command]
pub async fn audio_cache_import(
    app: AppHandle,
    db: State<'_, UserDb>,
    working_dir: String,
    path: String,
    conversation_id: Option<String>,
    code_session_id: Option<String>,
    overrides: BinaryOverrides,
) -> Result<StoredAudio, String> {
    let dir = cache_dir(&app)?;
    let owner = (conversation_id.as_deref(), code_session_id.as_deref());
    import_audio_in(&db, &dir, &working_dir, &path, owner, &overrides).await
}

/// Settings → Sound effects' Make a test sound: one take on the saved model
/// `id`, kept in the audio cache. Its hash.
#[tauri::command]
pub async fn sound_test_generation(
    app: AppHandle,
    db: State<'_, crate::db::InstanceDb>,
    user: State<'_, UserDb>,
    id: String,
) -> Result<String, String> {
    let host = crate::host_tools::media::media_host(&app);
    crate::host_tools::media::sound::test_sound(&host, (&db, &user), &id).await
}

/// Stop the test sound on `id`. False when none is being made.
#[tauri::command]
pub fn sound_test_stop(id: String) -> bool {
    use crate::host_tools::media::test_runs;
    test_runs::stop(&test_runs::sound_key(&id))
}
