//! `POST /api/v1/speak`: an answer read aloud for a browser, a guest's
//! included. The host makes the audio ([`Speech`]); core checks who asks and
//! how much.

use std::future::Future;
use std::pin::Pin;

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::http_api::routes::HttpApiState;

/// The longest text read aloud in one request: about four minutes.
pub const MAX_SPEECH_CHARS: usize = 4000;

pub type SpeechFuture = Pin<Box<dyn Future<Output = Result<Vec<u8>, String>> + Send>>;

/// The host's speech: `text` as WAV audio, in `voice` (the host's default
/// when `None`).
pub trait Speech: Send + Sync {
    fn speak(&self, text: String, voice: Option<String>) -> SpeechFuture;
}

/// The default when the host reads nothing aloud.
pub struct NoSpeech;

impl Speech for NoSpeech {
    fn speak(&self, _text: String, _voice: Option<String>) -> SpeechFuture {
        Box::pin(async { Err("Speech isn't available here.".to_string()) })
    }
}

#[derive(Deserialize)]
pub(crate) struct SpeakBody {
    text: String,
    /// Settings → Audio's voice, from the owner's own browser. A guest's is
    /// ignored: guests hear the default whatever the owner picked.
    #[serde(default)]
    voice: Option<String>,
}

/// A voice name koko could take (`af_heart`, or a blend such as
/// `af_sky.4+af_nicole.5`); anything else is dropped for the default.
fn voice_name(voice: &str) -> Option<String> {
    let voice = voice.trim();
    let fits = !voice.is_empty()
        && voice.len() <= 64
        && voice
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.+-".contains(c));
    fits.then(|| voice.to_string())
}

fn error(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

pub(crate) async fn speak(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
    Json(body): Json<SpeakBody>,
) -> Response {
    let role = match state
        .auth
        .authenticate_request(&headers, peer_ip.map(|e| e.0 .0))
    {
        Ok(r) => r,
        Err(c) => return error(c, "Unauthorized"),
    };
    // A guest, or an owner's device that may read.
    if role.is_owner() && !role.can_read() {
        return error(StatusCode::FORBIDDEN, "Read scope required");
    }
    let text = body.text.trim();
    if text.is_empty() {
        return error(StatusCode::BAD_REQUEST, "Nothing to read aloud.");
    }
    // A long answer is cut, not refused: its start is worth hearing.
    let text: String = text.chars().take(MAX_SPEECH_CHARS).collect();
    let voice = body
        .voice
        .as_deref()
        .filter(|_| role.is_owner())
        .and_then(voice_name);
    match state.speech.speak(text, voice).await {
        Ok(wav) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "audio/wav"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            wav,
        )
            .into_response(),
        Err(msg) => error(
            StatusCode::SERVICE_UNAVAILABLE,
            &state.core.redactor.redact(&msg),
        ),
    }
}
