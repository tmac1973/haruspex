//! Speech for `/api/v1/speak` (`haruspex_core::http_api::Speech`): an answer
//! read aloud for a browser, a guest's included, by the Kokoro engine the
//! owner's own Listen uses. It starts the engine if it isn't running.
//!
//! The voice is the app's default, not Settings → Audio's: a guest hears the
//! same voice whatever the owner picks, as on guest chat's old page.

use std::time::Duration;

use haruspex_core::http_api::{Speech, SpeechFuture};
use tauri::{AppHandle, Manager};

use crate::tts::TtsEngine;

const DEFAULT_VOICE: &str = "af_heart";

pub struct AppSpeech(pub AppHandle);

impl Speech for AppSpeech {
    fn speak(&self, text: String) -> SpeechFuture {
        let app = self.0.clone();
        Box::pin(async move { speak(&app, &text).await })
    }
}

async fn speak(app: &AppHandle, text: &str) -> Result<Vec<u8>, String> {
    let engine = app.state::<TtsEngine>();
    if !engine.is_ready().await {
        log::info!("[speak] starting the speech engine for a browser");
        engine
            .start_and_wait(app)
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
            "voice": DEFAULT_VOICE,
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
    Ok(crate::audio::wav_from_pcm16(
        &pcm,
        crate::tts::KOKO_SAMPLE_RATE,
    ))
}
