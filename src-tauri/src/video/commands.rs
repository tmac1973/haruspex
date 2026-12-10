//! `haruspex_services::video::ops`, with its Tauri commands.

pub use haruspex_services::video::ops::*;

use super::binaries::{self, BinaryOverrides, Tool, VideoBinariesStatus};
use super::paths;
use super::probe::{self, EpisodeProbe};
use std::path::Path;

/// Find ffmpeg, ffprobe and melt, honouring the paths set in Settings → Video editing.
#[tauri::command]
pub async fn video_binaries_status(overrides: BinaryOverrides) -> VideoBinariesStatus {
    haruspex_services::video::ops::video_binaries_status(overrides).await
}

/// Every clip in an episode folder (`episode` relative to the working folder;
/// empty for the working folder itself).
#[tauri::command]
pub async fn video_probe_folder(
    working_dir: String,
    episode: String,
    overrides: BinaryOverrides,
) -> Result<EpisodeProbe, String> {
    haruspex_services::video::ops::video_probe_folder(working_dir, episode, overrides).await
}

/// Make the episode folder when it is missing (`episode` relative to the
/// working folder). True when it was made. The Video sequence job calls it
/// before its first probe, since it writes a new episode.
#[tauri::command]
pub fn video_episode_ensure(working_dir: String, episode: String) -> Result<bool, String> {
    haruspex_services::video::ops::video_episode_ensure(working_dir, episode)
}

/// One clip: a path in the working folder, or the intro or outro set in
/// Settings → Video editing.
#[tauri::command]
pub async fn video_probe_file(
    working_dir: String,
    path: String,
    intro: String,
    outro: String,
    overrides: BinaryOverrides,
) -> Result<probe::ClipInfo, String> {
    haruspex_services::video::ops::video_probe_file(working_dir, path, intro, outro, overrides)
        .await
}

/// Put the bundled ffmpeg, ffprobe and melt on the PATH of the model's own
/// commands (Code tab, Shell tab), or take them off: on while Settings →
/// Video editing is on. Returns whether they are on, which they can't be
/// without the media bundle.
#[tauri::command]
pub async fn media_shims_set(app: tauri::AppHandle, enabled: bool) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || crate::media_env::set_shims(&app, enabled))
        .await
        .map_err(|e| e.to_string())?
}

/// The project's main track and what else is in it.
#[tauri::command]
pub async fn video_project_summary(
    working_dir: String,
    episode: String,
    project: Option<String>,
) -> Result<super::format::ProjectSummary, String> {
    haruspex_services::video::ops::video_project_summary(working_dir, episode, project).await
}

/// Make the main track hold a cut, creating the project if there is none.
#[tauri::command]
pub async fn video_project_cut(
    working_dir: String,
    episode: String,
    spec: super::project::CutSpec,
    settings: super::project::VideoSettings,
) -> Result<super::project::CutResult, String> {
    haruspex_services::video::ops::video_project_cut(working_dir, episode, spec, settings).await
}

/// Trim, remove or move one clip.
#[tauri::command]
pub async fn video_project_op(
    working_dir: String,
    episode: String,
    project: Option<String>,
    op: super::project::ProjectOp,
    settings: super::project::VideoSettings,
) -> Result<super::project::CutResult, String> {
    haruspex_services::video::ops::video_project_op(working_dir, episode, project, op, settings)
        .await
}

/// Start rendering a project in the background.
#[tauri::command]
pub async fn video_render_start(
    tasks: tauri::State<'_, crate::tasks::BackgroundTasks>,
    video: tauri::State<'_, super::tasks::VideoTasks>,
    request: super::tasks::RenderRequest,
) -> Result<crate::tasks::BackgroundTask, String> {
    haruspex_services::video::ops::video_render_start(&tasks, &video, request).await
}

/// libx264 and the hardware encoders melt can use here.
#[tauri::command]
pub async fn video_encoders_test(
    app: tauri::AppHandle,
    overrides: BinaryOverrides,
) -> Result<Vec<super::encode::EncoderOption>, String> {
    use tauri::Manager;
    let found = binaries::resolve(&overrides).await;
    let melt = found.require(Tool::Melt)?;
    let ffmpeg = binaries::hardware_probe_ffmpeg(&overrides).await;
    let scratch = app
        .path()
        .app_cache_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("haruspex"))
        .join("video-encoder-test");
    Ok(super::encode::test_encoders(ffmpeg.as_deref(), melt, &scratch).await)
}

/// Transcribe an episode's clips (or the ones named) with timestamps.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn video_transcribe(
    app: tauri::AppHandle,
    working_dir: String,
    episode: String,
    clips: Vec<String>,
    refresh: bool,
    settings: super::project::VideoSettings,
    job: String,
    on_progress: tauri::ipc::Channel<super::transcribe::TranscribeProgress>,
) -> Result<Vec<super::transcribe::Transcript>, String> {
    let episode = EpisodeClips {
        working_dir,
        episode,
        clips,
    };
    transcribe_episode(
        &super::transcriber(&app),
        episode,
        refresh,
        settings,
        job,
        to_channel(on_progress),
    )
    .await
}

/// Transcribe any sound or video file in the working folder, with each
/// word's time. Kept in `<working folder>/.haruspex/transcripts/`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn audio_transcribe(
    app: tauri::AppHandle,
    working_dir: String,
    path: String,
    language: Option<String>,
    refresh: bool,
    overrides: BinaryOverrides,
    job: String,
    on_progress: tauri::ipc::Channel<super::transcribe::TranscribeProgress>,
) -> Result<super::transcribe::Transcript, String> {
    let file = AudioFile {
        working_dir,
        path,
        language,
    };
    transcribe_file(
        &super::transcriber(&app),
        file,
        refresh,
        overrides,
        job,
        to_channel(on_progress),
    )
    .await
}

/// A clip's kept transcript, without transcribing: for the transcript
/// viewer, which also learns where to keep the clip's edit list.
#[tauri::command]
pub fn video_transcript_for(
    working_dir: String,
    path: String,
) -> Result<Option<super::transcribe::TranscriptFound>, String> {
    haruspex_services::video::ops::video_transcript_for(working_dir, path)
}

/// Stop a running transcription.
#[tauri::command]
pub fn video_transcribe_cancel(job: String) -> bool {
    haruspex_services::video::ops::video_transcribe_cancel(job)
}

/// Stretches of sound files in the working folder joined end to end into
/// one WAV: a speaking window's slices of its spoken lines.
#[tauri::command]
pub async fn audio_join(
    working_dir: String,
    parts: Vec<AudioSlice>,
    out: String,
    overrides: BinaryOverrides,
) -> Result<f64, String> {
    haruspex_services::video::ops::audio_join(working_dir, parts, out, overrides).await
}

/// The pauses in a sound file in the working folder, quieter than -35 dB
/// for at least `min_secs`.
#[tauri::command]
pub async fn audio_silences(
    working_dir: String,
    path: String,
    min_secs: f64,
    overrides: BinaryOverrides,
) -> Result<Vec<super::silence::SilenceRange>, String> {
    haruspex_services::video::ops::audio_silences(working_dir, path, min_secs, overrides).await
}

/// Sound files in the working folder joined end to end into one, each
/// crossfading into the next over `crossfade_secs`: songs made one after
/// another for a bed longer than one song. `out` is a `.wav` in the working
/// folder.
#[tauri::command]
pub async fn audio_crossfade_join(
    working_dir: String,
    parts: Vec<String>,
    crossfade_secs: f64,
    out: String,
    overrides: BinaryOverrides,
) -> Result<(), String> {
    haruspex_services::video::ops::audio_crossfade_join(
        working_dir,
        parts,
        crossfade_secs,
        out,
        overrides,
    )
    .await
}

/// Quiet stretches in a clip, in its own time.
#[tauri::command]
pub async fn video_silences(
    working_dir: String,
    path: String,
    min_secs: f64,
    noise_db: f64,
    settings: super::project::VideoSettings,
) -> Result<Vec<super::silence::SilenceRange>, String> {
    haruspex_services::video::ops::video_silences(working_dir, path, min_secs, noise_db, settings)
        .await
}

/// The cut's speech in the video's time.
#[tauri::command]
pub fn video_project_transcript(
    working_dir: String,
    episode: String,
    project: Option<String>,
) -> Result<super::transcribe::TimelineTranscript, String> {
    haruspex_services::video::ops::video_project_transcript(working_dir, episode, project)
}

/// Write the cut's captions as SRT: next to `render` when named, else next to
/// the newest render, else beside the project. Returns where.
#[tauri::command]
pub fn video_write_captions(
    working_dir: String,
    episode: String,
    project: Option<String>,
    render: Option<String>,
) -> Result<String, String> {
    haruspex_services::video::ops::video_write_captions(working_dir, episode, project, render)
}

/// Check chapters against YouTube's rules and write them beside the project.
#[tauri::command]
pub fn video_write_chapters(
    working_dir: String,
    episode: String,
    project: Option<String>,
    chapters: Vec<super::subtitles::Chapter>,
) -> Result<ChaptersWritten, String> {
    haruspex_services::video::ops::video_write_chapters(working_dir, episode, project, chapters)
}

/// Where a clip's picture changes shot.
#[tauri::command]
pub async fn video_scenes(
    working_dir: String,
    path: String,
    threshold: f64,
    settings: super::project::VideoSettings,
) -> Result<SceneCuts, String> {
    haruspex_services::video::ops::video_scenes(working_dir, path, threshold, settings).await
}

/// A numbered sheet of frames from a clip or from the cut.
#[tauri::command]
pub async fn video_frames(
    working_dir: String,
    episode: String,
    request: FrameRequest,
    settings: super::project::VideoSettings,
) -> Result<ContactSheet, String> {
    haruspex_services::video::ops::video_frames(working_dir, episode, request, settings).await
}

/// A generated clip with a sound from the audio cache under it, as a new
/// cache entry: a speaking clip (Wan2.2 S2V) with its speech, which plays
/// in the webview whatever sound, if any, the server put in the file.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn video_mux_audio(
    app: tauri::AppHandle,
    db: tauri::State<'_, crate::db::Database>,
    video_hash: String,
    audio_hash: String,
    title: Option<String>,
    conversation_id: Option<String>,
    code_session_id: Option<String>,
    overrides: BinaryOverrides,
) -> Result<crate::audio_cache::commands::StoredAudio, String> {
    let dir = crate::audio_cache::cache_dir(&app)?;
    let owner = (conversation_id.as_deref(), code_session_id.as_deref());
    mux_audio_in(
        &db,
        &dir,
        &video_hash,
        &audio_hash,
        title,
        owner,
        &overrides,
    )
    .await
}

/// A generated clip in the cache as WebM, a new cache entry: llama-toolchest
/// makes continued clips only as AVI, which the webview can't play.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn video_cache_webm(
    app: tauri::AppHandle,
    db: tauri::State<'_, crate::db::Database>,
    hash: String,
    title: Option<String>,
    conversation_id: Option<String>,
    code_session_id: Option<String>,
    overrides: BinaryOverrides,
) -> Result<crate::audio_cache::commands::StoredAudio, String> {
    let dir = crate::audio_cache::cache_dir(&app)?;
    let owner = (conversation_id.as_deref(), code_session_id.as_deref());
    cache_webm_in(&db, &dir, &hash, title, owner, &overrides).await
}

/// Take one full-size frame of a clip (the true last frame, the first, or one
/// at a time) as a PNG in the episode folder.
#[tauri::command]
pub async fn video_still_extract(
    app: tauri::AppHandle,
    working_dir: String,
    episode: String,
    request: StillRequest,
    settings: super::project::VideoSettings,
) -> Result<StillWritten, String> {
    use super::frames::{self, StillAt};
    use base64::Engine;
    let found = binaries::resolve(&settings.overrides).await;
    let ffmpeg = found.require(Tool::Ffmpeg)?.to_string();
    let (file, stem) = match (request.path.as_deref(), request.video_hash.as_deref()) {
        (Some(p), None) => {
            let f = paths::resolve_media(&working_dir, p, &settings.intro, &settings.outro)?;
            let stem = f
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("clip")
                .to_string();
            (f, stem)
        }
        (None, Some(h)) => (cached_clip(&app, h)?, format!("clip-{}", &h[..12])),
        _ => return Err("Give a clip's path or a generated clip, not both.".into()),
    };
    let (at, tag) = match (request.which.as_str(), request.at_secs) {
        ("last", None) => (StillAt::Last, "last".to_string()),
        ("first", None) => (StillAt::First, "first".to_string()),
        ("time", Some(t)) if t.is_finite() && t >= 0.0 => (StillAt::Secs(t), format!("t{t:.2}")),
        _ => return Err("Give at_secs with which = time, or which = first or last alone.".into()),
    };
    let episode_dir = paths::resolve_episode(&working_dir, &episode)?;
    let out = paths::still_target(
        &working_dir,
        &episode_dir,
        request.out.as_deref(),
        &format!("{stem}-{tag}.png"),
    )?;
    let (width, height) = frames::extract_still(&ffmpeg, &file, at, &out).await?;
    let jpeg = frames::preview_jpeg(&out, 960)?;
    Ok(StillWritten {
        path: paths::display_path(&working_dir, &out),
        width,
        height,
        preview_data_url: format!(
            "data:image/jpeg;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(jpeg)
        ),
    })
}

/// A clip for `upscale_video`: a generated one by `hash`, or a file in the
/// working folder by `path`, converted to MJPEG AVI and kept in the audio
/// cache, linked to the chat or Code session, with its size and length.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn video_upscale_input(
    app: tauri::AppHandle,
    db: tauri::State<'_, crate::db::Database>,
    working_dir: Option<String>,
    path: Option<String>,
    hash: Option<String>,
    conversation_id: Option<String>,
    code_session_id: Option<String>,
    settings: super::project::VideoSettings,
) -> Result<UpscaleInput, String> {
    let dir = crate::audio_cache::cache_dir(&app)?;
    upscale_input_in(
        &db,
        &dir,
        working_dir.as_deref().map(Path::new),
        (path.as_deref(), hash.as_deref()),
        (conversation_id.as_deref(), code_session_id.as_deref()),
        &settings.overrides,
    )
    .await
}

/// ffprobe a generated clip in the cache: its length, picture and sound.
#[tauri::command]
pub async fn video_probe_cached(
    app: tauri::AppHandle,
    hash: String,
    settings: super::project::VideoSettings,
) -> Result<probe::ClipInfo, String> {
    let found = binaries::resolve(&settings.overrides).await;
    let ffprobe = found.require(Tool::Ffprobe)?.to_string();
    let file = cached_clip(&app, &hash)?;
    probe::probe_file(&ffprobe, &file, hash).await
}

/// A thumbnail from a frame: of a clip or render (`path` and `at`), or of the
/// cut (`timeline_at`).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn video_thumbnail_from_frame(
    working_dir: String,
    episode: String,
    project: Option<String>,
    path: Option<String>,
    at: Option<f64>,
    timeline_at: Option<f64>,
    contain: bool,
    name: Option<String>,
    settings: super::project::VideoSettings,
) -> Result<ThumbnailWritten, String> {
    haruspex_services::video::ops::video_thumbnail_from_frame(
        working_dir,
        episode,
        project,
        path,
        at,
        timeline_at,
        contain,
        name,
        settings,
    )
    .await
}

/// A thumbnail from a picture the image backend made.
#[tauri::command]
pub fn video_thumbnail_from_image(
    working_dir: String,
    episode: String,
    project: Option<String>,
    image_base64: String,
    contain: bool,
    name: Option<String>,
) -> Result<ThumbnailWritten, String> {
    haruspex_services::video::ops::video_thumbnail_from_image(
        working_dir,
        episode,
        project,
        image_base64,
        contain,
        name,
    )
}

/// A cached clip's file, by an already checked hash.
fn cached_clip(app: &tauri::AppHandle, hash: &str) -> Result<std::path::PathBuf, String> {
    if !crate::blob_cache::is_valid_hash(hash) {
        return Err("That is not a generated clip's hash.".into());
    }
    crate::audio_cache::protocol::locate(app, hash)
        .map(|(_, path)| path)
        .map_err(|_| "That clip is no longer in the cache.".to_string())
}

/// A progress channel as a [`TranscribeProgressFn`].
fn to_channel(
    channel: tauri::ipc::Channel<super::transcribe::TranscribeProgress>,
) -> TranscribeProgressFn {
    std::sync::Arc::new(move |p| {
        let _ = channel.send(p);
    })
}
