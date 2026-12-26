//! koko, the Kokoro text-to-speech sidecar: starting it, and streaming its
//! speech as samples or into a WAV. The app's `tts` adds playback on this
//! computer's speakers and the commands.

use crate::audio_cache::MAX_AUDIO_BYTES;
use crate::sidecar_process::SidecarChild;
use futures_util::StreamExt;
use log::{info, warn, Level};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::time::sleep;

use crate::sidecar_util::{
    base_url, clear_logs, http_client, kill_child, new_log_buffer, ports, require_ready,
    resource_roots, snapshot_logs, start_sidecar, timing, LogBuffer, SidecarHost, SidecarStart,
    SidecarStatus, LOOPBACK,
};

const TTS_PORT: u16 = ports::TTS;

/// Lifecycle state of the koko TTS sidecar. Aliased onto the shared
/// `SidecarStatus` so all three sidecars share one wire shape.
type TtsStatus = SidecarStatus;

/// How long `start_and_wait` waits for koko to load its model.
const READY_WAIT: Duration = timing::HEALTH_POLL_TIMEOUT;
/// How long it waits when koko first has to download its model and voices
/// (about 350 MB), as a server or an install without them does.
const DOWNLOAD_WAIT: Duration = timing::HEALTH_POLL_TIMEOUT_SLOW;
const READY_INTERVAL: Duration = Duration::from_millis(500);

/// The koko sidecar.
pub struct KokoServer {
    child: Mutex<Option<SidecarChild>>,
    status: Arc<Mutex<TtsStatus>>,
    log_buffer: LogBuffer,
    /// How long the start under way may take: longer while koko downloads.
    ready_wait: std::sync::Mutex<Duration>,
    /// Held while [`KokoServer::revive`] looks and starts, so that two callers
    /// don't stop each other's start.
    reviving: Mutex<()>,
}

impl Default for KokoServer {
    fn default() -> Self {
        Self::new()
    }
}

/// Pick a path to pass koko via `--model` / `--data`.
///
/// Preference order:
///   1. `<resource_dir>/<subdir>/<filename>` if it exists. This is the
///      bundled location — populated in dev (the files live under
///      src-tauri/) and in prod when tauri.conf.json's bundle.resources
///      ships them.
///   2. `<app_data_dir>/tts/<subdir>/<filename>` as a writable fallback.
///      Returned even if the file doesn't exist yet, because koko will
///      auto-download missing models to whatever path it's given — the
///      important property is that the parent directory is writable, so
///      the download doesn't blow up against a read-only AppImage mount.
///
/// Returns None only if neither directory could be resolved (extremely
/// unusual — would indicate a Tauri config problem).
fn resolve_koko_path(
    roots: &[PathBuf],
    app_data_dir: &Option<PathBuf>,
    subdir: &str,
    filename: &str,
) -> Option<PathBuf> {
    if let Some(bundled) = roots
        .iter()
        .map(|r| r.join(subdir).join(filename))
        .find(|p| p.exists())
    {
        return Some(bundled);
    }
    if let Some(ad) = app_data_dir {
        let writable_dir = ad.join("tts").join(subdir);
        if let Err(e) = std::fs::create_dir_all(&writable_dir) {
            warn!("Failed to create koko model dir {:?}: {}", writable_dir, e);
            return None;
        }
        return Some(writable_dir.join(filename));
    }
    None
}

/// koko's model and its voices. Preferred location is a resource root (the
/// source tree's src-tauri/{checkpoints,data}/ in dev, the resource dir in
/// prod when tauri.conf.json's bundle.resources ships them). Falls back to a
/// writable path under app_data_dir/tts/ so koko's built-in download won't hit
/// a read-only AppImage mount if the bundle was built without the models.
fn koko_files(roots: &[PathBuf], data_dir: Option<&Path>) -> (Option<PathBuf>, Option<PathBuf>) {
    let data_dir = data_dir.map(Path::to_path_buf);
    (
        resolve_koko_path(roots, &data_dir, "checkpoints", "kokoro-v1.0.onnx"),
        resolve_koko_path(roots, &data_dir, "data", "voices-v1.0.bin"),
    )
}

impl KokoServer {
    pub fn new() -> Self {
        Self {
            child: Mutex::new(None),
            status: Arc::new(Mutex::new(TtsStatus::Stopped)),
            log_buffer: new_log_buffer(),
            ready_wait: std::sync::Mutex::new(READY_WAIT),
            reviving: Mutex::new(()),
        }
    }

    /// Start koko with its model found under `host`'s resources, or else
    /// kept under `data_dir/tts/`. Does nothing while it is starting or up.
    pub async fn start(&self, host: &SidecarHost, data_dir: Option<&Path>) -> Result<(), String> {
        {
            let status = self.status.lock().await;
            if *status == TtsStatus::Ready || *status == TtsStatus::Starting {
                return Ok(());
            }
        }

        self.stop().await?;

        info!("Starting Kokoro TTS server on port {}", TTS_PORT);

        let roots = resource_roots(host.resource_dir.as_deref());
        let (model_path, data_path) = koko_files(&roots, data_dir);
        let downloads = [&model_path, &data_path]
            .into_iter()
            .any(|p| p.as_deref().is_some_and(|p| !p.exists()));
        let wait = if downloads {
            info!("koko is downloading its model and voices first (about 350 MB)");
            DOWNLOAD_WAIT
        } else {
            READY_WAIT
        };
        if let Ok(mut w) = self.ready_wait.lock() {
            *w = wait;
        }

        let mut args: Vec<String> = Vec::new();
        if let Some(p) = &model_path {
            args.push("--model".into());
            args.push(p.to_string_lossy().into_owned());
        }
        if let Some(p) = &data_path {
            args.push("--data".into());
            args.push(p.to_string_lossy().into_owned());
        }
        args.extend([
            "openai".into(),
            "--ip".into(),
            LOOPBACK.into(),
            "--port".into(),
            TTS_PORT.to_string(),
        ]);

        // espeak-rs-sys bakes the build-time path into the binary for espeak-ng-data.
        // Set ESPEAK_DATA_PATH to our bundled copy so phonemization works.
        let mut env = Vec::new();
        if let Some(espeak_data) = roots
            .iter()
            .map(|r| r.join("binaries").join("espeak-ng-data"))
            .find(|p| p.exists())
        {
            env.push((
                "ESPEAK_DATA_PATH",
                espeak_data.to_string_lossy().to_string(),
            ));
        }

        // A stdout line containing "listening" flips status Starting → Ready
        // (koko's readiness signal).
        //
        // Health-poll fallback. koko's root `/` endpoint may return 4xx
        // depending on version, so we accept *any* response (not just
        // 2xx) as "process is up". The primary readiness signal is the
        // "listening" stdout sniff — this just covers the case where koko
        // buffers stdout past the moment it starts accepting connections.
        let spec = SidecarStart {
            name: "koko",
            id: "koko",
            port: TTS_PORT,
            args,
            env,
            ready_markers: &["listening", "Listening"],
            stderr_level: Level::Warn,
            health_url: format!("{}/", base_url(TTS_PORT)),
            accept_any: true,
            health_timeout: wait,
        };
        start_sidecar(host, spec, &self.child, &self.status, &self.log_buffer).await
    }

    pub async fn stop(&self) -> Result<(), String> {
        kill_child(&self.child, "koko").await?;
        *self.status.lock().await = TtsStatus::Stopped;
        Ok(())
    }

    pub async fn is_ready(&self) -> bool {
        *self.status.lock().await == TtsStatus::Ready
    }

    /// Start the server if it is not up, and wait for it to be ready, so the
    /// caller can synthesize as soon as this returns.
    pub async fn start_and_wait(
        &self,
        host: &SidecarHost,
        data_dir: Option<&Path>,
    ) -> Result<(), String> {
        self.start(host, data_dir).await?;
        let wait = self.ready_wait.lock().map_or(READY_WAIT, |w| *w);
        let deadline = tokio::time::Instant::now() + wait;
        while tokio::time::Instant::now() < deadline {
            match &*self.status.lock().await {
                TtsStatus::Ready => return Ok(()),
                TtsStatus::Error(e) => return Err(format!("TTS server failed: {e}")),
                _ => {}
            }
            sleep(READY_INTERVAL).await;
        }
        Err("TTS server failed to become ready".to_string())
    }

    /// Whether koko answers, whatever it says.
    pub async fn answers(&self) -> bool {
        let client = http_client(timing::SHORT_HTTP_TIMEOUT);
        client.get(base_url(TTS_PORT)).send().await.is_ok()
    }

    /// For a caller in the middle of speaking: start koko again if it is gone,
    /// or for the first time. An error when it can't be up soon, also because
    /// its files would have to be downloaded first.
    pub async fn revive(&self, host: &SidecarHost, data_dir: Option<&Path>) -> Result<(), String> {
        let _one = self.reviving.lock().await;
        // The bare status can still be `Ready` just after a crash.
        if self.is_ready().await && self.answers().await {
            return Ok(());
        }
        let roots = resource_roots(host.resource_dir.as_deref());
        let (model, voices) = koko_files(&roots, data_dir);
        if ![model, voices].iter().flatten().all(|p| p.exists()) {
            return Err("Kokoro's files aren't on this computer".into());
        }
        if *self.status.lock().await != TtsStatus::Starting {
            self.stop().await?;
        }
        self.start_and_wait(host, data_dir).await
    }

    pub async fn get_logs(&self) -> Vec<String> {
        snapshot_logs(&self.log_buffer).await
    }

    pub async fn clear_logs(&self) {
        clear_logs(&self.log_buffer).await;
    }

    /// Speak `text`, handing each piece of audio to `on_samples` as koko
    /// streams it; see [`stream_speech`]. Refused unless koko is ready.
    pub async fn stream(
        &self,
        text: &str,
        voice: &str,
        speed: f32,
        on_samples: impl FnMut(Vec<f32>) -> bool,
    ) -> Result<usize, String> {
        require_ready(&self.status, "TTS server not ready").await?;
        stream_speech(text, voice, speed, on_samples).await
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
        require_ready(&self.status, "TTS server not ready").await?;
        let mut wav = WavWriter::create(path, MAX_AUDIO_BYTES)?;
        let mut failed = None;
        let streamed = stream_speech(text, voice, speed, |samples| match wav.write(&samples) {
            Ok(()) => true,
            Err(e) => {
                failed = Some(e);
                false
            }
        })
        .await;
        let result = match (streamed, failed) {
            (Err(e), _) | (_, Some(e)) => Err(e),
            (Ok(0), None) => Err("TTS produced no audio".to_string()),
            (Ok(samples), None) => wav
                .finish()
                .map(|()| samples as f64 / SAMPLE_RATE.get() as f64),
        };
        if result.is_err() {
            let _ = std::fs::remove_file(path);
        }
        result
    }
}

/// koko's PCM: 16-bit signed little-endian, mono, at this rate.
pub const KOKO_SAMPLE_RATE: u32 = 24_000;
pub const SAMPLE_RATE: std::num::NonZeroU32 = std::num::NonZeroU32::new(KOKO_SAMPLE_RATE).unwrap();

/// Turns streamed 16-bit PCM into samples. A network chunk can end halfway
/// through a sample, so its odd byte waits for the next chunk.
#[derive(Default)]
pub(crate) struct PcmDecoder {
    carry: Option<u8>,
}

impl PcmDecoder {
    pub(crate) fn push(&mut self, bytes: &[u8]) -> Vec<f32> {
        let joined;
        let bytes = match self.carry.take() {
            Some(first) => {
                joined = [&[first], bytes].concat();
                &joined[..]
            }
            None => bytes,
        };
        let (pairs, rest) = bytes.as_chunks::<2>();
        self.carry = rest.first().copied();
        pairs
            .iter()
            .map(|pair| i16::from_le_bytes(*pair) as f32 / 32768.0)
            .collect()
    }
}

/// What ends a sentence for koko.
const SENTENCE_ENDS: [char; 5] = ['.', '!', '?', ';', ':'];

/// `text` without sentences that are only punctuation. koko ends its whole
/// stream at one, though its log says it sent everything: "shows: . A red
/// sky" stops after "shows". Markdown made plain makes them, as a bold
/// "Here is what it shows:" before a list comes out "shows: .".
///
/// A mark is dropped at the start, or when only whitespace separates it from
/// the last one. Marks with nothing between them ("?!", "...") stay.
fn without_empty_sentences(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if SENTENCE_ENDS.contains(&c) {
            let before = out.trim_end();
            let spaced = before.len() < out.len();
            if before.is_empty() || (spaced && before.ends_with(SENTENCE_ENDS)) {
                continue;
            }
        }
        out.push(c);
    }
    out
}

/// A request for koko to speak `text` as raw PCM. With a `speed` it is
/// streamed a sentence at a time; without one it comes back whole.
pub fn speech_request(
    client: &reqwest::Client,
    text: &str,
    voice: &str,
    speed: Option<f32>,
) -> reqwest::RequestBuilder {
    let mut body = serde_json::json!({
        "model": "tts-1",
        "input": text,
        "voice": voice,
        "response_format": "pcm"
    });
    if let Some(speed) = speed {
        body["speed"] = speed.into();
        body["stream"] = true.into();
    }
    client
        .post(format!("{}/v1/audio/speech", base_url(TTS_PORT)))
        .json(&body)
}

/// Ask koko to speak `text` and hand each piece of audio to `on_samples` as
/// it arrives. koko streams raw PCM one sentence at a time, far faster than
/// it plays. `on_samples` returns false to stop early. Returns how many
/// samples came.
async fn stream_speech(
    text: &str,
    voice: &str,
    speed: f32,
    mut on_samples: impl FnMut(Vec<f32>) -> bool,
) -> Result<usize, String> {
    let text = &without_empty_sentences(text);
    if text.trim().is_empty() {
        return Err("No text to speak".to_string());
    }
    info!(
        "TTS request: {} chars, voice='{}', speed {}",
        text.len(),
        voice,
        speed
    );

    // No total timeout: a long text streams for longer than any fixed limit.
    // A stalled koko is caught between chunks instead.
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| format!("TTS client: {}", e))?;

    let resp = speech_request(&client, text, voice, Some(speed))
        .send()
        .await
        .map_err(|e| format!("TTS request failed: {}", e))?;

    if !resp.status().is_success() {
        let err_text = resp.text().await.unwrap_or_default();
        return Err(format!("TTS failed: {}", err_text));
    }

    let mut stream = resp.bytes_stream();
    let mut pcm = PcmDecoder::default();
    let mut samples = 0usize;
    let started = std::time::Instant::now();
    while let Some(chunk) = StreamExt::next(&mut stream).await {
        let chunk = chunk.map_err(|e| format!("Failed to read TTS response: {}", e))?;
        let decoded = pcm.push(&chunk);
        if decoded.is_empty() {
            continue;
        }
        if samples == 0 {
            info!("TTS first audio after {} ms", started.elapsed().as_millis());
        }
        samples += decoded.len();
        if !on_samples(decoded) {
            break;
        }
    }

    info!(
        "TTS streamed {} samples ({:.1}s)",
        samples,
        samples as f32 / SAMPLE_RATE.get() as f32
    );
    Ok(samples)
}

/// A 16-bit mono WAV written as samples arrive. The header's sizes are
/// filled in by `finish`.
struct WavWriter {
    file: std::io::BufWriter<std::fs::File>,
    data_bytes: u64,
    max_bytes: u64,
}

const WAV_HEADER_BYTES: u64 = 44;

impl WavWriter {
    fn create(path: &Path, max_bytes: u64) -> Result<Self, String> {
        let file =
            std::fs::File::create(path).map_err(|e| format!("Failed to write audio: {}", e))?;
        let mut w = Self {
            file: std::io::BufWriter::new(file),
            data_bytes: 0,
            max_bytes,
        };
        w.header()?;
        Ok(w)
    }

    fn header(&mut self) -> Result<(), String> {
        use std::io::Write;
        let rate = SAMPLE_RATE.get();
        let data = u32::try_from(self.data_bytes).unwrap_or(u32::MAX);
        let h = crate::wav::wav_header(rate, data);
        self.file
            .write_all(&h)
            .map_err(|e| format!("Failed to write audio: {}", e))
    }

    fn write(&mut self, samples: &[f32]) -> Result<(), String> {
        use std::io::Write;
        let add = samples.len() as u64 * 2;
        if WAV_HEADER_BYTES + self.data_bytes + add > self.max_bytes {
            return Err(format!(
                "The speech is over the {} MB cache limit: make it shorter.",
                self.max_bytes / (1024 * 1024)
            ));
        }
        let bytes: Vec<u8> = samples
            .iter()
            .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
            .collect();
        self.file
            .write_all(&bytes)
            .map_err(|e| format!("Failed to write audio: {}", e))?;
        self.data_bytes += add;
        Ok(())
    }

    fn finish(mut self) -> Result<(), String> {
        use std::io::{Seek, SeekFrom, Write};
        self.file
            .seek(SeekFrom::Start(0))
            .map_err(|e| format!("Failed to write audio: {}", e))?;
        self.header()?;
        self.file
            .flush()
            .map_err(|e| format!("Failed to write audio: {}", e))
    }
}

/// Speech made into the audio cache, for the player and `generate_speech`.
#[derive(Clone, Debug, serde::Serialize, ts_rs::TS)]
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
pub async fn synthesize_to_cache(
    koko: &KokoServer,
    sidecars: &crate::sidecar_util::SidecarHost,
    data_dir: Option<&Path>,
    db: &crate::db::UserDb,
    dir: &Path,
    text: String,
    voice: String,
    speed: Option<f32>,
    title: Option<String>,
    conversation_id: Option<String>,
    code_session_id: Option<String>,
) -> Result<StoredSpeech, String> {
    koko.start_and_wait(sidecars, data_dir).await?;
    let temp = dir.join(crate::audio_cache::store::temp_name());
    let speed = speed.unwrap_or(1.0).clamp(SPEED_RANGE.0, SPEED_RANGE.1);
    let seconds = koko.synthesize_to_file(&text, &voice, speed, &temp).await?;
    let stored = crate::audio_cache::store::store_file(
        db,
        dir,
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
pub async fn stretch_cached(
    db: &crate::db::UserDb,
    dir: &Path,
    hash: String,
    factor: f64,
    title: Option<String>,
    conversation_id: Option<String>,
    code_session_id: Option<String>,
    overrides: crate::video::binaries::BinaryOverrides,
) -> Result<StoredSpeech, String> {
    let chain = atempo_chain(factor)?;
    let src = crate::audio_cache::store::cached_path(db, dir, &hash)?;
    let found = crate::video::binaries::resolve(&overrides).await;
    let ffmpeg = found.require(crate::video::binaries::Tool::Ffmpeg)?;
    let temp = dir.join(crate::audio_cache::store::temp_name());
    stretch_file(ffmpeg, &src, &chain, &temp).await?;
    let wav = std::fs::read(&temp).map_err(|e| format!("Can't read the audio: {e}"))?;
    let seconds = crate::wav::wav_seconds(&wav);
    let stored = crate::audio_cache::store::store_file(
        db,
        dir,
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
    Ok(crate::wav::wav_seconds(&wav))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_of_only_punctuation_are_dropped() {
        // The read-aloud that stopped: a bold line before a list, made plain.
        assert_eq!(
            without_empty_sentences("the picture shows: . A red sky."),
            "the picture shows:  A red sky."
        );
        assert_eq!(without_empty_sentences(". A red sky"), " A red sky");
        assert_eq!(without_empty_sentences("Dark; ! Light"), "Dark;  Light");
        assert_eq!(
            without_empty_sentences("Dark.  . ? Light"),
            "Dark.    Light"
        );
        assert_eq!(without_empty_sentences(" . "), "  ");
    }

    #[test]
    fn punctuation_with_words_or_no_gap_stays() {
        for text in [
            "Wait... what?! Fine.",
            "Version 3.5: it works.",
            "A red sky, . then dark",
            "Edited — . and done",
        ] {
            assert_eq!(without_empty_sentences(text), text);
        }
    }

    use crate::test_util::temp_dir;

    #[test]
    fn pcm_decoder_reads_little_endian_samples() {
        let mut pcm = PcmDecoder::default();
        let got = pcm.push(&[0x00, 0x40, 0x00, 0xc0, 0xff, 0x7f]);
        assert_eq!(got, vec![0.5, -0.5, 32767.0 / 32768.0]);
        assert_eq!(pcm.carry, None);
    }

    #[test]
    fn pcm_decoder_carries_a_sample_split_across_chunks() {
        let mut pcm = PcmDecoder::default();
        assert_eq!(pcm.push(&[0x00, 0x40, 0x00]), vec![0.5]);
        assert_eq!(pcm.push(&[]), Vec::<f32>::new());
        assert_eq!(pcm.push(&[0xc0]), vec![-0.5]);
        assert_eq!(pcm.push(&[0x00]), Vec::<f32>::new());
        assert_eq!(pcm.push(&[0x40, 0x00, 0x40]), vec![0.5, 0.5]);
    }

    #[test]
    fn wav_writer_fills_in_the_sizes_on_finish() {
        let dir = temp_dir("wav");
        let path = dir.join("s.wav");
        let mut wav = WavWriter::create(&path, 1024).unwrap();
        wav.write(&[0.5, -0.5]).unwrap();
        wav.write(&[1.5]).unwrap();
        wav.finish().unwrap();
        let b = std::fs::read(&path).unwrap();
        assert_eq!(b.len(), 44 + 6);
        assert_eq!(&b[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(b[4..8].try_into().unwrap()), 36 + 6);
        assert_eq!(u32::from_le_bytes(b[24..28].try_into().unwrap()), 24_000);
        assert_eq!(&b[36..40], b"data");
        assert_eq!(u32::from_le_bytes(b[40..44].try_into().unwrap()), 6);
        let s = |i: usize| i16::from_le_bytes(b[44 + i * 2..46 + i * 2].try_into().unwrap());
        assert_eq!((s(0), s(1), s(2)), (16383, -16383, 32767), "clamped");
    }

    #[test]
    fn wav_writer_refuses_to_pass_its_limit() {
        let dir = temp_dir("wav-limit");
        let mut wav = WavWriter::create(&dir.join("s.wav"), 44 + 4).unwrap();
        wav.write(&[0.0, 0.0]).unwrap();
        let err = wav.write(&[0.0]).unwrap_err();
        assert!(err.contains("cache limit"), "{err}");
    }

    #[test]
    fn resolve_koko_path_prefers_the_bundled_file() {
        let root = temp_dir("bundled");
        let res = root.join("res");
        std::fs::create_dir_all(res.join("checkpoints")).unwrap();
        std::fs::write(res.join("checkpoints").join("model.onnx"), b"x").unwrap();
        let data = root.join("data");
        let got = resolve_koko_path(
            &[root.join("absent"), res.clone()],
            &Some(data.clone()),
            "checkpoints",
            "model.onnx",
        );
        assert_eq!(got, Some(res.join("checkpoints").join("model.onnx")));
        assert!(
            !data.exists(),
            "the writable fallback is not created when unused"
        );
    }

    #[test]
    fn resolve_koko_path_falls_back_to_a_created_writable_dir() {
        let root = temp_dir("fallback");
        let res = root.join("res");
        let data = root.join("data");
        let got = resolve_koko_path(&[res], &Some(data.clone()), "data", "voices.bin");
        let want = data.join("tts").join("data").join("voices.bin");
        assert_eq!(got, Some(want.clone()));
        assert!(want.parent().unwrap().is_dir());
        assert!(
            !want.exists(),
            "the file itself is left for koko to download"
        );

        let got = resolve_koko_path(&[], &Some(data.clone()), "data", "voices.bin");
        assert_eq!(got, Some(want));
    }

    #[test]
    fn resolve_koko_path_is_none_without_a_usable_dir() {
        let root = temp_dir("none");
        let res = root.join("res");
        assert_eq!(resolve_koko_path(&[res], &None, "data", "v.bin"), None);
        assert_eq!(resolve_koko_path(&[], &None, "data", "v.bin"), None);

        // An app data "dir" that is really a file cannot hold the model dir.
        let blocker = root.join("file");
        std::fs::write(&blocker, b"x").unwrap();
        assert_eq!(
            resolve_koko_path(&[], &Some(blocker), "data", "v.bin"),
            None
        );
    }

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
        let before = crate::wav::wav_seconds(&std::fs::read(&src).unwrap());
        let after = crate::wav::wav_seconds(&std::fs::read(&out).unwrap());
        assert!((after - before * 1.25).abs() < 0.01, "{before} -> {after}");
    }
}
