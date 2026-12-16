//! Push-to-talk from a browser: a clip the page recorded with its own
//! microphone, staged on this computer, turned into text by the video tools'
//! whisper-server. The window records with this computer's microphone
//! instead (the app's `audio` and `whisper` commands).

use std::path::{Path, PathBuf};
use std::time::Duration;

use haruspex_core::models::DownloadProgress;

use crate::models::{
    download_whisper, ModelManager, WhisperDownload, WHISPER_BASE, WHISPER_VIDEO,
    WHISPER_VIDEO_MODEL,
};
use crate::video::binaries::{self, BinaryOverrides, Tool};
use crate::video::transcribe::{language_for, Transcriber};

const BASE_MODEL: &str = "ggml-base.en.bin";

/// The whisper file Settings → Audio → Speech model names: large-v3-turbo,
/// or the small English model.
fn speech_model(turbo: bool) -> (&'static str, &'static WhisperDownload) {
    if turbo {
        (WHISPER_VIDEO_MODEL, &WHISPER_VIDEO)
    } else {
        (BASE_MODEL, &WHISPER_BASE)
    }
}

/// The speech model, downloaded the first time.
async fn model_path(
    models: &ModelManager,
    progress: &(dyn Fn(DownloadProgress) + Send + Sync),
    turbo: bool,
) -> Result<PathBuf, String> {
    let (name, download) = speech_model(turbo);
    let path = models.models_dir().join("whisper").join(name);
    if path.exists() {
        return Ok(path);
    }
    let _slot = models.begin_download(&format!("whisper:{name}"))?;
    download_whisper(
        models,
        progress,
        name,
        download,
        ("Downloading speech model", "Verifying speech model"),
    )
    .await
    .map(PathBuf::from)
}

/// The clip at `clip` (anything ffmpeg reads: a browser's WebM or MP4) as
/// mono 16 kHz WAV, which whisper-server takes.
async fn as_wav16(bin: &str, clip: &Path) -> Result<Vec<u8>, String> {
    let args: Vec<String> = vec![
        "-i".into(),
        clip.to_string_lossy().into_owned(),
        "-vn".into(),
        "-ac".into(),
        "1".into(),
        "-ar".into(),
        "16000".into(),
        "-f".into(),
        "wav".into(),
        "-".into(),
    ];
    crate::video::ffmpeg_checked(bin, &args, Duration::from_secs(60), "Reading the recording").await
}

/// What `clip` says, or "" for silence.
pub async fn transcribe_clip(
    transcriber: &Transcriber,
    models: &ModelManager,
    progress: &(dyn Fn(DownloadProgress) + Send + Sync),
    overrides: &BinaryOverrides,
    clip: &Path,
    turbo: bool,
) -> Result<String, String> {
    let found = binaries::resolve(overrides).await;
    let bin = found.require(Tool::Ffmpeg)?.to_string();
    let wav = as_wav16(&bin, clip).await?;
    let model = model_path(models, progress, turbo).await?;
    let _lease = transcriber.lease(&model).await?;
    let (segments, _) = transcriber
        .whisper
        .0
        .transcribe_segments(wav, language_for(&model))
        .await?;
    Ok(joined(segments.iter().map(|s| s.text.as_str())))
}

/// Whisper's segments as one line.
fn joined<'a>(segments: impl Iterator<Item = &'a str>) -> String {
    segments
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_picks_the_model() {
        assert_eq!(speech_model(true).0, WHISPER_VIDEO_MODEL);
        assert_eq!(speech_model(false).0, BASE_MODEL);
    }

    #[test]
    fn segments_join_into_one_line() {
        assert_eq!(
            joined([" Hello there.", "", " How are you? "].into_iter()),
            "Hello there. How are you?"
        );
        assert_eq!(joined(std::iter::empty()), "");
    }
}
