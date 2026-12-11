//! Speech for `/api/v1/speak` (`haruspex_core::http_api::Speech`): an answer
//! read aloud for a browser, a guest's included, by the Kokoro engine the
//! owner's own Listen uses. It starts the engine if it isn't running.
//!
//! The voice is the app's default unless the owner's own browser names
//! Settings → Audio's: a guest hears the same voice whatever the owner
//! picks, as on guest chat's old page.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use haruspex_core::http_api::{Speech, SpeechFuture};

use crate::sidecar_util::SidecarHost;
use crate::tts::KokoServer;

const DEFAULT_VOICE: &str = "af_heart";

/// koko, with what it needs to start.
#[derive(Clone)]
pub struct KokoSpeech {
    pub koko: Arc<KokoServer>,
    pub host: SidecarHost,
    pub data_dir: Option<PathBuf>,
}

impl Speech for KokoSpeech {
    fn speak(&self, text: String, voice: Option<String>) -> SpeechFuture {
        let this = self.clone();
        Box::pin(async move { this.speak(&text, voice.as_deref()).await })
    }
}

impl KokoSpeech {
    async fn speak(&self, text: &str, voice: Option<&str>) -> Result<Vec<u8>, String> {
        if !self.koko.is_ready().await {
            log::info!("[speak] starting the speech engine for a browser");
            self.koko
                .start_and_wait(&self.host, self.data_dir.as_deref())
                .await
                .map_err(|_| "The speech engine didn't start.".to_string())?;
        }
        let client = crate::sidecar_util::http_client(Duration::from_secs(120));
        let response = client
            .post(format!(
                "http://127.0.0.1:{}/v1/audio/speech",
                crate::sidecar_util::ports::TTS
            ))
            .json(&serde_json::json!({
                "model": "tts-1",
                "input": text,
                "voice": voice.unwrap_or(DEFAULT_VOICE),
                "response_format": "pcm"
            }))
            .send()
            .await
            .map_err(|e| {
                log::warn!("[speak] speech unreachable: {e}");
                "Speech isn't available.".to_string()
            })?;
        if !response.status().is_success() {
            log::warn!("[speak] speech failed: {}", response.status());
            return Err("Speech isn't available.".to_string());
        }
        let pcm = response
            .bytes()
            .await
            .map_err(|_| "The speech was cut off.".to_string())?;
        if pcm.len() < 100 {
            return Err("The speech came back empty.".to_string());
        }
        Ok(crate::wav::wav_from_pcm16(
            &pcm,
            crate::tts::KOKO_SAMPLE_RATE,
        ))
    }
}
