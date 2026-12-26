//! Typed Tauri commands for Rust-backed Shell tab turns.

use std::sync::Arc;

use haruspex_core::shell::{
    ShellSendTurnRequest, ShellTurnAck, ShellTurnOutcome, ShellTurnService,
};

use crate::webview_delegates::{DesktopTurnOptions, WebViewExternalToolDelegate};

#[tauri::command]
pub async fn shell_send_turn(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, Arc<ShellTurnService>>,
    external: tauri::State<'_, Arc<WebViewExternalToolDelegate>>,
    req: ShellSendTurnRequest,
    desktop: Option<DesktopTurnOptions>,
) -> Result<ShellTurnAck, String> {
    let (external, host) = DesktopTurnOptions::for_turn(desktop, external.inner(), &window);
    service.send_turn_as_host(req, None, external, host)
}

#[tauri::command]
pub fn shell_cancel_turn(
    service: tauri::State<'_, Arc<ShellTurnService>>,
    session_id: String,
) -> Result<bool, String> {
    Ok(service.cancel_turn(None, &session_id))
}

#[tauri::command]
pub fn shell_turn_running(
    service: tauri::State<'_, Arc<ShellTurnService>>,
    session_id: String,
    turn_id: String,
) -> Result<bool, String> {
    Ok(service.turn_running(None, &session_id, &turn_id))
}

/// What a tab's latest turn has left so far: the messages it added.
#[tauri::command]
pub fn shell_turn_outcome(
    service: tauri::State<'_, Arc<ShellTurnService>>,
    session_id: String,
) -> Result<Option<ShellTurnOutcome>, String> {
    Ok(service.turn_outcome(None, &session_id))
}

#[tauri::command]
pub fn shell_steer_turn(
    service: tauri::State<'_, Arc<ShellTurnService>>,
    session_id: String,
    message: String,
    interrupts: Option<bool>,
) -> Result<bool, String> {
    Ok(service.steer_turn(None, &session_id, message, interrupts.unwrap_or_default()))
}
