//! `haruspex_services::inference`, with its Tauri commands.

pub use haruspex_services::inference::*;

/// Main entry point: walk the detection chain and return the richest
/// backend that responds successfully.
#[tauri::command]
pub async fn probe_inference_server(
    base_url: String,
    api_key: Option<String>,
) -> Result<ProbeResult, String> {
    haruspex_services::inference::probe_inference_server(base_url, api_key).await
}
