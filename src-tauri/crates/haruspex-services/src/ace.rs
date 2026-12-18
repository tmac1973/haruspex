//! acestep.cpp's `ace-server` as a music server, reached directly rather
//! than through llama-toolchest.
//!
//! A song is two jobs: `POST /lm` composes (it fills in BPM, key and the
//! audio codes), `POST /synth` renders, and `GET /job?id=` is polled for
//! each. The finished song comes back from `/job?id=&result=1` as
//! `multipart/mixed` beside its latent; `audio_store_url` keeps the audio
//! part. Calls go through `comfy.rs`'s client like toolchest's: no `Origin`
//! (ace-server answers no preflight), no proxy, one cancel table. It has no
//! API key, so none is sent.

use crate::comfy::{ComfyCall, ComfyError, ImageServer};

pub const ACE_SERVER: ImageServer = ImageServer {
    secret: "",
    name: "ace-server",
    one_at_a_time: None,
};

/// A call whose answer is JSON (or text, or nothing). Cancelled with
/// `comfy_cancel`, whose table these calls share.
pub async fn ace_json(call: ComfyCall) -> Result<serde_json::Value, ComfyError> {
    crate::comfy::json_from(call, ACE_SERVER).await
}

/// True when ace-server can decode `bytes` as a song: it reads WAV and MP3
/// only, and ignores any other `audio` or `ref_audio` part without saying so.
pub fn ace_decodes(bytes: &[u8]) -> bool {
    let wav = bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE";
    let id3 = bytes.starts_with(b"ID3");
    // An MPEG audio frame: 11 sync bits, then not the reserved version.
    let frame = bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] & 0xE0 == 0xE0;
    wav || id3 || frame
}

/// True for a part an ACE-Step server must have converted before it can
/// read it: a song (`audio` or `ref_audio`) that isn't WAV or MP3.
/// llama-toolchest's ACE answers such a song with "Failed to decode audio";
/// ace-server drops it without saying so.
pub fn needs_wav(part: &crate::comfy::FilePart) -> bool {
    matches!(part.field.as_str(), "audio" | "ref_audio") && !ace_decodes(&part.bytes)
}

/// The songs of an upload as an ACE-Step server (`who`) reads them: WAV and
/// MP3 go as they are, and any other song (FLAC, OGG) is made a 16-bit WAV
/// with `ffmpeg` first. Other parts are left alone. Without an ffmpeg, such
/// a song is refused before anything is sent.
pub async fn songs_readable(
    parts: Vec<crate::comfy::FilePart>,
    overrides: &crate::video::binaries::BinaryOverrides,
    who: &str,
) -> Result<Vec<crate::comfy::FilePart>, ComfyError> {
    if !parts.iter().any(needs_wav) {
        return Ok(parts);
    }
    let invalid = |message: String| ComfyError::Invalid { message };
    let ffmpeg =
        crate::video::binaries::resolve_tool(crate::video::binaries::Tool::Ffmpeg, overrides)
            .await
            .map_err(|e| invalid(format!("{who} reads only WAV and MP3, and {e}")))?;
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        if !needs_wav(&part) {
            out.push(part);
            continue;
        }
        let bytes = to_wav(&ffmpeg, &part.bytes).await.map_err(|e| {
            invalid(format!(
                "{} couldn't be made a WAV for {who}: {e}",
                part.filename
            ))
        })?;
        let stem = part
            .filename
            .rsplit_once('.')
            .map_or(part.filename.as_str(), |(stem, _)| stem);
        out.push(crate::comfy::FilePart {
            field: part.field,
            filename: format!("{stem}.wav"),
            bytes,
        });
    }
    Ok(out)
}

/// [`songs_readable`] for ace-server.
pub async fn ace_readable(
    parts: Vec<crate::comfy::FilePart>,
    overrides: &crate::video::binaries::BinaryOverrides,
) -> Result<Vec<crate::comfy::FilePart>, ComfyError> {
    songs_readable(parts, overrides, ACE_SERVER.name).await
}

/// `bytes`' first sound as a 16-bit WAV, through temporary files: a WAV
/// written to a pipe has no length in its header.
async fn to_wav(ffmpeg: &str, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let dir = std::env::temp_dir();
    let id = uuid::Uuid::new_v4();
    let input = dir.join(format!("haruspex-ace-{id}.in"));
    let output = dir.join(format!("haruspex-ace-{id}.wav"));
    let result = async {
        tokio::fs::write(&input, bytes)
            .await
            .map_err(|e| e.to_string())?;
        let mut cmd = tokio::process::Command::new(ffmpeg);
        cmd.args(["-nostdin", "-hide_banner", "-v", "error", "-y", "-i"])
            .arg(&input)
            .args(["-vn", "-map", "0:a:0", "-c:a", "pcm_s16le", "-f", "wav"])
            .arg(&output)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        crate::media_env::prepare_child(&mut cmd);
        let run = cmd
            .output()
            .await
            .map_err(|e| format!("could not run ffmpeg: {e}"))?;
        if !run.status.success() {
            return Err("it has no sound ffmpeg can read".to_string());
        }
        tokio::fs::read(&output).await.map_err(|e| e.to_string())
    }
    .await;
    let _ = tokio::fs::remove_file(&input).await;
    let _ = tokio::fs::remove_file(&output).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comfy::FilePart;
    use crate::video::binaries::{self, BinaryOverrides};

    fn part(name: &str, bytes: &[u8]) -> FilePart {
        FilePart {
            field: "ref_audio".into(),
            filename: name.into(),
            bytes: bytes.to_vec(),
        }
    }

    #[test]
    fn ace_server_decodes_wav_and_mp3_only() {
        assert!(ace_decodes(b"RIFF\0\0\0\0WAVEfmt "));
        assert!(ace_decodes(b"ID3\x04\0\0"));
        assert!(ace_decodes(&[0xFF, 0xFB, 0x90, 0x64]));
        assert!(!ace_decodes(b"fLaC\0\0\0\x22"));
        assert!(!ace_decodes(b"OggS\0\x02"));
        assert!(!ace_decodes(b"RIFF\0\0\0\0AVI "));
        assert!(!ace_decodes(b""));
    }

    #[test]
    fn only_a_song_that_is_not_wav_or_mp3_is_converted() {
        assert!(needs_wav(&part("a.flac", b"fLaC\0\0\0\x22")));
        assert!(needs_wav(&FilePart {
            field: "audio".into(),
            ..part("a.ogg", b"OggS\0\x02")
        }));
        assert!(!needs_wav(&part("a.wav", b"RIFF\0\0\0\0WAVEfmt ")));
        assert!(!needs_wav(&part("a.mp3", b"ID3\x04\0\0")));
        // A picture beside a song is no song.
        assert!(!needs_wav(&FilePart {
            field: "start_image".into(),
            ..part("a.png", b"\x89PNG")
        }));
    }

    #[tokio::test]
    async fn wav_and_mp3_go_as_they_are_without_ffmpeg() {
        let parts = vec![
            part("a.wav", b"RIFF\0\0\0\0WAVEfmt "),
            part("b.mp3", b"ID3\x04\0\0"),
        ];
        // An ffmpeg that isn't there: it must not be looked for.
        let none = BinaryOverrides {
            ffmpeg: "/nonexistent/ffmpeg".into(),
            ..Default::default()
        };
        let out = ace_readable(parts.clone(), &none).await.unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].bytes, parts[0].bytes);
        assert_eq!(out[1].filename, "b.mp3");
    }

    /// Needs an ffmpeg on PATH; skipped where there is none.
    #[tokio::test]
    async fn a_flac_reference_is_sent_as_a_wav() {
        let Some(ffmpeg) = binaries::resolve(&BinaryOverrides::default()).await.ffmpeg else {
            return;
        };
        let made = tokio::process::Command::new(&ffmpeg.path)
            .args(["-nostdin", "-loglevel", "error", "-f", "lavfi", "-i"])
            .args([
                "sine=frequency=440:duration=1",
                "-c:a",
                "flac",
                "-f",
                "flac",
                "pipe:1",
            ])
            .output()
            .await
            .unwrap();
        assert!(made.status.success() && made.stdout.starts_with(b"fLaC"));
        let out = ace_readable(
            vec![part("song.v2.flac", &made.stdout)],
            &BinaryOverrides::default(),
        )
        .await
        .unwrap();
        assert_eq!(out[0].field, "ref_audio");
        assert_eq!(out[0].filename, "song.v2.wav");
        assert!(ace_decodes(&out[0].bytes));
        // A real length in the header, not a pipe's placeholder.
        let data_len = u32::from_le_bytes(out[0].bytes[4..8].try_into().unwrap());
        assert_eq!(data_len as usize, out[0].bytes.len() - 8);
    }

    #[tokio::test]
    async fn a_song_with_no_sound_is_refused_before_sending() {
        if binaries::resolve(&BinaryOverrides::default())
            .await
            .ffmpeg
            .is_none()
        {
            return;
        }
        let err = ace_readable(
            vec![part("x.ogg", b"OggS not really")],
            &BinaryOverrides::default(),
        )
        .await
        .err()
        .expect("refused");
        assert!(matches!(err, ComfyError::Invalid { .. }), "{err}");
        assert!(err.to_string().contains("x.ogg"), "{err}");
    }
}
