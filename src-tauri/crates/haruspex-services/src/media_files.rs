//! Saving cached pictures and sounds into the working folder, and importing
//! or converting sound files into the audio cache.

use crate::audio_cache::store::{dropped_mime, store_dropped, store_file, temp_name, StoredAudio};
use crate::fs_tools::path::{
    refuse_if_exists, resolve_in_workdir, workdir_path_for_write, write_bytes_to_workdir,
};
use crate::video::binaries::{self, BinaryOverrides, Tool};
use std::path::Path;
use std::time::Duration;

/// [`fs_save_cached_image`], with the cache it reads passed in.
pub async fn save_cached_image_in(
    db: &crate::db::UserDb,
    dir: &std::path::Path,
    hash: &str,
    workdir: &str,
    rel_path: &str,
    overwrite: Option<bool>,
) -> Result<(), String> {
    let workdir = workdir_path_for_write(workdir)?;
    let resolved = resolve_in_workdir(&workdir, rel_path)?;
    refuse_if_exists(&resolved, overwrite, rel_path)?;
    let bytes = crate::image_cache::store::read_cached(db, dir, hash)
        .map_err(|_| "That picture is no longer cached; make it again.".to_string())?;
    write_bytes_to_workdir(&resolved, &bytes).await
}

/// [`fs_save_cached_audio`], with the cache it reads passed in.
pub async fn save_cached_audio_in(
    db: &crate::db::UserDb,
    dir: &std::path::Path,
    hash: &str,
    workdir: &str,
    rel_path: &str,
    overwrite: Option<bool>,
) -> Result<(), String> {
    let workdir = workdir_path_for_write(workdir)?;
    let resolved = resolve_in_workdir(&workdir, rel_path)?;
    refuse_if_exists(&resolved, overwrite, rel_path)?;
    let bytes = crate::audio_cache::store::read_bytes(db, dir, hash)
        .map_err(|_| "That file is no longer cached; make it again.".to_string())?;
    write_bytes_to_workdir(&resolved, &bytes).await
}

/// Whether a dropped file is one ffmpeg converts before it is stored.
pub fn converts_on_drop(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    CONVERTED_ON_DROP.contains(&ext.to_ascii_lowercase().as_str())
}

pub const CONVERTED_ON_DROP: [&str; 4] = ["wma", "m4a", "aac", "opus"];

/// How long converting one dropped file may take.
const CONVERT_TIMEOUT: Duration = Duration::from_secs(2 * 60);

/// The 320 kbps MP3 a dropped file becomes when its FLAC is over the cache
/// limit: about 2.4 MB a minute, against FLAC's 5 to 9.
const MP3_FALLBACK: [&str; 6] = ["-c:a", "libmp3lame", "-b:a", "320k", "-f", "mp3"];

/// `path` as stereo FLAC, or as MP3 when the FLAC is over `limit` bytes,
/// with the type it is in.
pub async fn convert_dropped(
    ffmpeg: &str,
    path: &Path,
    dir: &Path,
    limit: u64,
) -> Result<(Vec<u8>, &'static str), String> {
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return Err("The dropped file could not be found.".into());
    }
    let flac = run_ffmpeg(ffmpeg, path, dir, &["-c:a", "flac", "-f", "flac"]).await?;
    if flac.len() as u64 <= limit {
        return Ok((flac, "audio/flac"));
    }
    let mp3 = run_ffmpeg(ffmpeg, path, dir, &MP3_FALLBACK).await?;
    Ok((mp3, "audio/mpeg"))
}

/// `path`'s first audio stream in stereo, encoded by `codec` (ffmpeg's
/// arguments), by way of a file in `dir`: FLAC and MP3 written to a pipe
/// lack their length, which the player then can't show.
async fn run_ffmpeg(
    ffmpeg: &str,
    path: &Path,
    dir: &Path,
    codec: &[&str],
) -> Result<Vec<u8>, String> {
    let out = dir.join(temp_name());
    let mut cmd = tokio::process::Command::new(ffmpeg);
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-vn", "-ac", "2"])
        .args(codec)
        .arg("-y")
        .arg(&out)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    crate::media_env::prepare_child(&mut cmd);
    let run = tokio::time::timeout(CONVERT_TIMEOUT, cmd.output()).await;
    let result = match run {
        Err(_) => Err("Converting the file took too long.".to_string()),
        Ok(Err(e)) => Err(format!("Could not run ffmpeg: {e}")),
        Ok(Ok(o)) if !o.status.success() => {
            let err = String::from_utf8_lossy(&o.stderr);
            let line = err.lines().last().unwrap_or("").trim();
            Err(format!("ffmpeg could not convert the file: {line}"))
        }
        Ok(Ok(_)) => {
            std::fs::read(&out).map_err(|e| format!("Could not read the converted file: {e}"))
        }
    };
    let _ = std::fs::remove_file(&out);
    result
}

/// [`audio_cache_import`] with the cache passed in, for a caller in Rust.
pub async fn import_audio_in(
    db: &crate::db::UserDb,
    dir: &Path,
    working_dir: &str,
    path: &str,
    (conversation_id, code_session_id): (Option<&str>, Option<&str>),
    overrides: &BinaryOverrides,
) -> Result<StoredAudio, String> {
    let file = resolve_in_workdir(Path::new(working_dir), path)?;
    if !file.is_file() {
        return Err(format!(
            "No file named {} in the working folder.",
            path.trim()
        ));
    }
    if dropped_mime(&file).is_some() {
        return store_dropped(db, dir, &file, conversation_id, code_session_id);
    }
    let found = binaries::resolve(overrides).await;
    let ffmpeg = found.require(Tool::Ffmpeg)?;
    let temp = dir.join(temp_name());
    let mut cmd = tokio::process::Command::new(ffmpeg);
    cmd.args(["-nostdin", "-hide_banner", "-v", "error", "-y", "-i"])
        .arg(&file)
        .args(["-vn", "-map", "0:a:0", "-c:a", "pcm_s16le", "-f", "wav"])
        .arg(&temp)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    crate::media_env::prepare_child(&mut cmd);
    let out = cmd
        .output()
        .await
        .map_err(|e| format!("could not run ffmpeg: {e}"))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("{} has no sound Haruspex can read.", path.trim()));
    }
    store_file(
        db,
        dir,
        &temp,
        "audio/wav",
        None,
        None,
        conversation_id,
        code_session_id,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::temp_dir;

    fn files(dir: &Path) -> usize {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_file())
            .count()
    }

    #[test]
    fn only_formats_the_cache_cannot_play_are_converted() {
        for name in ["a.wma", "b.M4A", "c.aac", "d.opus"] {
            assert!(converts_on_drop(Path::new(name)), "{name}");
        }
        for name in ["a.mp3", "b.flac", "c.ogg", "d.wav", "notes.txt", "wma"] {
            assert!(!converts_on_drop(Path::new(name)), "{name}");
        }
    }

    /// Needs an ffmpeg on PATH; skipped where there is none.
    #[tokio::test]
    async fn a_dropped_aac_becomes_flac_or_mp3_when_that_is_too_large() {
        let Some(ffmpeg) = binaries::resolve(&BinaryOverrides::default()).await.ffmpeg else {
            return;
        };
        let dir = temp_dir("audio-convert");
        let src = temp_dir("audio-convert-src");
        // ADTS, not M4A: the bundled ffmpeg has no MP4 muxer.
        let aac = src.join("tone.aac");
        let made = tokio::process::Command::new(&ffmpeg.path)
            .args(["-nostdin", "-loglevel", "error", "-f", "lavfi", "-i"])
            .args([
                "sine=frequency=440:duration=1",
                "-c:a",
                "aac",
                "-f",
                "adts",
                "-y",
            ])
            .arg(&aac)
            .status()
            .await
            .unwrap();
        assert!(made.success());
        let (flac, mime) = convert_dropped(
            &ffmpeg.path,
            &aac,
            &dir,
            crate::audio_cache::MAX_AUDIO_BYTES,
        )
        .await
        .unwrap();
        assert_eq!((&flac[..4], mime), (&b"fLaC"[..], "audio/flac"));
        let (mp3, mime) = convert_dropped(&ffmpeg.path, &aac, &dir, 1000)
            .await
            .unwrap();
        assert_eq!(mime, "audio/mpeg");
        assert!(mp3.starts_with(b"ID3") || mp3[0] == 0xff, "an MP3");
        assert!(mp3.len() < flac.len());
        assert_eq!(files(&dir), 0, "no temp file left");

        let text = src.join("notes.wma");
        std::fs::write(&text, b"not audio").unwrap();
        let max = crate::audio_cache::MAX_AUDIO_BYTES;
        assert!(convert_dropped(&ffmpeg.path, &text, &dir, max)
            .await
            .is_err());
        let gone = src.join("gone.wma");
        assert!(convert_dropped(&ffmpeg.path, &gone, &dir, max)
            .await
            .is_err());
    }
}
