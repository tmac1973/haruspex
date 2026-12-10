//! The video tools live in `haruspex_services::video`; this adds their Tauri
//! commands.

pub use haruspex_services::video::*;

pub mod commands;

use tauri::{AppHandle, Manager};

/// Hold the video whisper-server for `model`; see
/// [`haruspex_services::video::transcribe::lease_server`].
pub async fn lease_whisper(
    app: &AppHandle,
    model: &std::path::Path,
) -> Result<transcribe::WhisperLease, String> {
    transcribe::lease_server(
        &crate::sidecar_util::sidecar_host(app),
        &app.state::<crate::whisper::VideoWhisper>(),
        model,
    )
    .await
}
