//! Push-to-talk from a browser: a clip the page recorded with its own
//! microphone, staged on this computer, turned into text by [`crate::stt`].
//! The window records with this computer's microphone instead (the app's
//! `audio` and `stt` commands).

use std::path::Path;
use std::time::Duration;

use crate::stt::{Heard, SpeechHost, SpeechToText, Wants};
use crate::video::binaries::{self, BinaryOverrides, Tool};

/// The clip at `clip` (anything ffmpeg reads: a browser's WebM or MP4) as
/// mono 16 kHz WAV, which both speech models take.
async fn as_wav16(bin: &str, clip: &Path) -> Result<Vec<u8>, String> {
    let args: Vec<String> = vec![
        "-i".into(),
        clip.to_string_lossy().into_owned(),
        "-vn".into(),
        "-ac".into(),
        "1".into(),
        "-ar".into(),
        "16000".into(),
        "-c:a".into(),
        "pcm_s16le".into(),
        "-f".into(),
        "wav".into(),
        "-".into(),
    ];
    crate::video::ffmpeg_checked(bin, &args, Duration::from_secs(60), "Reading the recording").await
}

/// What `clip` says, or "" for silence.
pub async fn transcribe_clip(
    stt: &SpeechToText,
    host: &SpeechHost<'_>,
    overrides: &BinaryOverrides,
    clip: &Path,
    wants: Wants,
) -> Result<Heard, String> {
    let found = binaries::resolve(overrides).await;
    let bin = found.require(Tool::Ffmpeg)?.to_string();
    let wav = as_wav16(&bin, clip).await?;
    stt.lease(host, wants).await?.transcribe(wav).await
}
