//! Read aloud on this computer's speakers, over koko
//! (`haruspex_services::tts::KokoServer`), and the TTS commands.

use crate::db::Database;
use crate::sidecar_util::sidecar_host;
use log::{error, warn};
use serde::Serialize;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager};

pub use haruspex_services::tts::{KokoServer, SAMPLE_RATE};

// TtsEngine is Send + Sync because it only contains Send+Sync types.
// Audio playback happens on a dedicated thread (not stored in the struct).
pub struct TtsEngine {
    koko: Arc<KokoServer>,
    playing: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
}

impl TtsEngine {
    pub fn new() -> Self {
        Self {
            koko: Arc::new(KokoServer::new()),
            playing: Arc::new(AtomicBool::new(false)),
            stop_flag: Arc::new(AtomicBool::new(false)),
        }
    }

    /// The koko sidecar itself, for a caller with no window (`/api/v1/speak`).
    pub fn koko(&self) -> Arc<KokoServer> {
        Arc::clone(&self.koko)
    }

    pub async fn stop(&self) -> Result<(), String> {
        self.koko.stop().await?;
        self.stop_flag.store(true, Ordering::SeqCst);
        Ok(())
    }

    pub async fn is_ready(&self) -> bool {
        self.koko.is_ready().await
    }

    /// Start the server if it is not up, and wait for it to be ready, so the
    /// caller can synthesize as soon as this returns.
    pub async fn start_and_wait(&self, app: &AppHandle) -> Result<(), String> {
        let data = app.path().app_data_dir().ok();
        self.koko
            .start_and_wait(&sidecar_host(app), data.as_deref())
            .await
    }

    pub async fn get_logs(&self) -> Vec<String> {
        self.koko.get_logs().await
    }

    pub async fn clear_logs(&self) {
        self.koko.clear_logs().await;
    }

    /// Speak `text`, starting as soon as koko has the first sentence.
    ///
    /// The audio is queued on the player while the rest arrives. Returns once
    /// the stream ends; playback carries on until `is_playing` turns false.
    pub async fn synthesize_and_play(
        &self,
        text: &str,
        voice: &str,
        output_device: Option<&str>,
    ) -> Result<(), String> {
        if !self.koko.is_ready().await {
            return Err("TTS server not ready".to_string());
        }

        self.stop_flag.store(false, Ordering::SeqCst);
        self.playing.store(true, Ordering::SeqCst);

        let (tx, rx) = std::sync::mpsc::channel::<Vec<f32>>();
        let playing = Arc::clone(&self.playing);
        let stop_flag = Arc::clone(&self.stop_flag);
        let device_name = output_device.unwrap_or("").to_string();
        // A dedicated thread, because OutputStream is not Send on macOS.
        std::thread::spawn(move || play_queued(rx, &device_name, &playing, &stop_flag));

        // A send fails once the player has gone (stopped, or no device).
        let streamed = self
            .koko
            .stream(text, voice, 1.0, |samples| {
                !self.stop_flag.load(Ordering::SeqCst) && tx.send(samples).is_ok()
            })
            .await;
        drop(tx);
        match streamed {
            Ok(0) if !self.stop_flag.load(Ordering::SeqCst) => {
                Err("TTS produced no audio".to_string())
            }
            Ok(_) => Ok(()),
            Err(e) => {
                self.stop_playback();
                Err(e)
            }
        }
    }

    /// Write koko's speech for `text` to a WAV at `path`, as it streams in.
    /// Returns its length in seconds.
    pub async fn synthesize_to_file(
        &self,
        text: &str,
        voice: &str,
        speed: f32,
        path: &Path,
    ) -> Result<f64, String> {
        self.koko.synthesize_to_file(text, voice, speed, path).await
    }

    pub fn stop_playback(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
    }

    pub fn is_playing(&self) -> bool {
        self.playing.load(Ordering::SeqCst)
    }
}

/// Play the samples `rx` brings until the sender is dropped and the queue
/// has drained, or until `stop_flag` is set.
fn play_queued(
    rx: std::sync::mpsc::Receiver<Vec<f32>>,
    device_name: &str,
    playing: &AtomicBool,
    stop_flag: &AtomicBool,
) {
    use rodio::{DeviceSinkBuilder, Player};
    use std::sync::mpsc::RecvTimeoutError;

    let stream = if device_name.is_empty() || device_name == "System Default" {
        DeviceSinkBuilder::open_default_sink()
    } else {
        // Use rodio's re-exported cpal to get a compatible Device type
        use rodio::cpal::traits::HostTrait;
        let host = rodio::cpal::default_host();
        let found = host.output_devices().ok().and_then(|devices| {
            devices
                .into_iter()
                .find(|d| crate::audio::device_name(d) == device_name)
        });
        match found {
            Some(device) => DeviceSinkBuilder::from_device(device).and_then(|b| b.open_stream()),
            None => {
                warn!("Output device '{}' not found, using default", device_name);
                DeviceSinkBuilder::open_default_sink()
            }
        }
    };

    let stream = match stream {
        Ok(s) => s,
        Err(e) => {
            error!("Audio output error: {}", e);
            playing.store(false, Ordering::SeqCst);
            return;
        }
    };

    let sink = Player::connect_new(stream.mixer());
    let tick = Duration::from_millis(100);
    let mut more = true;
    while !stop_flag.load(Ordering::SeqCst) {
        if more {
            match rx.recv_timeout(tick) {
                Ok(samples) => sink.append(rodio::buffer::SamplesBuffer::new(
                    rodio::nz!(1),
                    SAMPLE_RATE,
                    samples,
                )),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => more = false,
            }
        } else if sink.empty() {
            break;
        } else {
            std::thread::sleep(tick);
        }
    }

    if stop_flag.load(Ordering::SeqCst) {
        sink.stop();
    }
    playing.store(false, Ordering::SeqCst);
}

// Tauri commands

#[tauri::command]
pub async fn tts_initialize(
    app: AppHandle,
    state: tauri::State<'_, TtsEngine>,
) -> Result<(), String> {
    state.start_and_wait(&app).await
}

#[tauri::command]
pub async fn tts_synthesize_and_play(
    state: tauri::State<'_, TtsEngine>,
    text: String,
    // Required: the TS caller always resolves this to `DEFAULT_TTS_VOICE`
    // before invoking, so there's a single default (audit X5).
    voice: String,
    output_device: Option<String>,
) -> Result<(), String> {
    state
        .synthesize_and_play(&text, &voice, output_device.as_deref())
        .await
}

/// Speech made into the audio cache, for the player and `generate_speech`.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct StoredSpeech {
    pub hash: String,
    pub mime: String,
    #[ts(type = "number")]
    pub bytes: u64,
    pub seconds: f64,
}

/// The slowest and fastest `speed` koko is asked for.
const SPEED_RANGE: (f32, f32) = (0.5, 2.0);

/// Speak `text` into a WAV in the audio cache, linked to the chat or Code
/// session that asked. Starts koko if it isn't running.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn tts_synthesize_to_cache(
    app: AppHandle,
    state: tauri::State<'_, TtsEngine>,
    db: tauri::State<'_, Database>,
    text: String,
    voice: String,
    speed: Option<f32>,
    title: Option<String>,
    conversation_id: Option<String>,
    code_session_id: Option<String>,
) -> Result<StoredSpeech, String> {
    state.start_and_wait(&app).await?;
    let dir = crate::audio_cache::cache_dir(&app)?;
    let temp = dir.join(crate::audio_cache::commands::temp_name());
    let speed = speed.unwrap_or(1.0).clamp(SPEED_RANGE.0, SPEED_RANGE.1);
    let seconds = state
        .synthesize_to_file(&text, &voice, speed, &temp)
        .await?;
    let stored = crate::audio_cache::commands::store_file(
        &db,
        &dir,
        &temp,
        "audio/wav",
        title,
        Some((seconds * 1000.0).round() as i64),
        conversation_id.as_deref(),
        code_session_id.as_deref(),
    )
    .await?;
    Ok(StoredSpeech {
        hash: stored.hash,
        mime: stored.mime,
        bytes: stored.bytes,
        seconds,
    })
}

/// The `atempo` chain for `factor`: each step within 0.5–2, as ffmpeg's
/// filter wants, so any pace is reached with the pitch kept.
pub fn atempo_chain(factor: f64) -> Result<String, String> {
    if !factor.is_finite() || !(0.1..=10.0).contains(&factor) {
        return Err(format!("A speed of {factor} is out of reach; use 0.1–10."));
    }
    let mut left = factor;
    let mut steps = Vec::new();
    while left < 0.5 {
        steps.push("atempo=0.5".to_string());
        left /= 0.5;
    }
    while left > 2.0 {
        steps.push("atempo=2.0".to_string());
        left /= 2.0;
    }
    steps.push(format!("atempo={left:.6}"));
    Ok(steps.join(","))
}

/// A cached WAV played `factor` times as fast (0.8 is slower and 1.25 times
/// as long), pitch kept, into a new cache entry: the pace for an engine that
/// can't speak at another speed itself.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn audio_stretch(
    app: AppHandle,
    db: tauri::State<'_, Database>,
    hash: String,
    factor: f64,
    title: Option<String>,
    conversation_id: Option<String>,
    code_session_id: Option<String>,
    overrides: crate::video::binaries::BinaryOverrides,
) -> Result<StoredSpeech, String> {
    let chain = atempo_chain(factor)?;
    let dir = crate::audio_cache::cache_dir(&app)?;
    let src = crate::audio_cache::commands::cached_path(&db, &dir, &hash)?;
    let found = crate::video::binaries::resolve(&overrides).await;
    let ffmpeg = found.require(crate::video::binaries::Tool::Ffmpeg)?;
    let temp = dir.join(crate::audio_cache::commands::temp_name());
    stretch_file(ffmpeg, &src, &chain, &temp).await?;
    let wav = std::fs::read(&temp).map_err(|e| format!("Can't read the audio: {e}"))?;
    let seconds = crate::speech_server::wav_seconds(&wav);
    let stored = crate::audio_cache::commands::store_file(
        &db,
        &dir,
        &temp,
        "audio/wav",
        title,
        Some((seconds * 1000.0).round() as i64),
        conversation_id.as_deref(),
        code_session_id.as_deref(),
    )
    .await?;
    Ok(StoredSpeech {
        hash: stored.hash,
        mime: stored.mime,
        bytes: stored.bytes,
        seconds,
    })
}

/// A sound file in the working folder played `factor` times as fast, pitch
/// kept, into another there: a replacement take fitted to the gap it fills.
/// Returns the new file's length in seconds.
#[tauri::command]
pub async fn audio_stretch_file(
    working_dir: String,
    from: String,
    to: String,
    factor: f64,
    overrides: crate::video::binaries::BinaryOverrides,
) -> Result<f64, String> {
    let chain = atempo_chain(factor)?;
    let root = std::path::Path::new(&working_dir);
    let src = crate::fs_tools::resolve_in_workdir(root, &from)?;
    let out = crate::fs_tools::resolve_in_workdir(root, &to)?;
    if !out.to_string_lossy().to_ascii_lowercase().ends_with(".wav") {
        return Err("The stretched file must be a .wav.".into());
    }
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Can't make {}: {e}", dir.display()))?;
    }
    let found = crate::video::binaries::resolve(&overrides).await;
    let ffmpeg = found.require(crate::video::binaries::Tool::Ffmpeg)?;
    stretch_file(ffmpeg, &src, &chain, &out).await?;
    let wav = std::fs::read(&out).map_err(|e| format!("Can't read the audio: {e}"))?;
    Ok(crate::speech_server::wav_seconds(&wav))
}

async fn stretch_file(ffmpeg: &str, src: &Path, chain: &str, out: &Path) -> Result<(), String> {
    let mut cmd = tokio::process::Command::new(ffmpeg);
    cmd.args(["-nostdin", "-hide_banner", "-v", "error", "-y", "-i"])
        .arg(src)
        .args(["-af", chain, "-c:a", "pcm_s16le", "-map_metadata", "-1"])
        .args(["-fflags", "+bitexact", "-f", "wav"])
        .arg(out)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    crate::video::prepare_child(&mut cmd);
    let done = tokio::time::timeout(Duration::from_secs(600), cmd.output())
        .await
        .map_err(|_| "Changing the pace took too long".to_string())?
        .map_err(|e| format!("could not run ffmpeg: {e}"))?;
    if !done.status.success() {
        let _ = std::fs::remove_file(out);
        let err = String::from_utf8_lossy(&done.stderr);
        return Err(format!(
            "Changing the pace failed: {}",
            err.lines().next().unwrap_or("ffmpeg failed")
        ));
    }
    Ok(())
}

#[tauri::command]
pub fn tts_stop_playback(state: tauri::State<'_, TtsEngine>) -> Result<(), String> {
    state.stop_playback();
    Ok(())
}

#[tauri::command]
pub fn tts_is_playing(state: tauri::State<'_, TtsEngine>) -> bool {
    state.is_playing()
}

#[tauri::command]
pub async fn tts_is_initialized(state: tauri::State<'_, TtsEngine>) -> Result<bool, ()> {
    Ok(state.is_ready().await)
}

#[tauri::command]
pub async fn get_tts_logs(state: tauri::State<'_, TtsEngine>) -> Result<Vec<String>, ()> {
    Ok(state.get_logs().await)
}

#[tauri::command]
pub async fn clear_tts_logs(state: tauri::State<'_, TtsEngine>) -> Result<(), ()> {
    state.clear_logs().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atempo_chains_stay_within_half_to_double() {
        assert_eq!(atempo_chain(0.8).unwrap(), "atempo=0.800000");
        assert_eq!(atempo_chain(0.3).unwrap(), "atempo=0.5,atempo=0.600000");
        assert_eq!(
            atempo_chain(5.0).unwrap(),
            "atempo=2.0,atempo=2.0,atempo=1.250000"
        );
        assert!(atempo_chain(0.0).is_err());
        assert!(atempo_chain(f64::NAN).is_err());
    }

    /// 0.8 makes a WAV 1.25 times as long, within 10 ms. Needs ffmpeg on PATH.
    #[tokio::test]
    #[ignore = "needs ffmpeg"]
    async fn stretching_by_0_8_makes_it_a_quarter_longer() {
        let dir = crate::test_util::temp_dir("tts_stretch");
        let src = dir.join("in.wav");
        let ok = tokio::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=f=300:d=4",
                "-ar",
                "24000",
            ])
            .args(["-ac", "1", "-c:a", "pcm_s16le", "-map_metadata", "-1"])
            .args(["-fflags", "+bitexact"])
            .arg(&src)
            .status()
            .await
            .unwrap();
        assert!(ok.success());
        let out = dir.join("out.wav");
        stretch_file("ffmpeg", &src, &atempo_chain(0.8).unwrap(), &out)
            .await
            .unwrap();
        let before = crate::speech_server::wav_seconds(&std::fs::read(&src).unwrap());
        let after = crate::speech_server::wav_seconds(&std::fs::read(&out).unwrap());
        assert!((after - before * 1.25).abs() < 0.01, "{before} -> {after}");
    }
}
