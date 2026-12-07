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

/// The host's speech: `text` as WAV audio.
pub trait Speech: Send + Sync {
    fn speak(&self, text: String) -> SpeechFuture;
}

/// The default when the host reads nothing aloud.
pub struct NoSpeech;

impl Speech for NoSpeech {
    fn speak(&self, _text: String) -> SpeechFuture {
        Box::pin(async { Err("Speech isn't available here.".to_string()) })
    }
}

#[derive(Deserialize)]
pub(crate) struct SpeakBody {
    text: String,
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
    match state.speech.speak(text).await {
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
