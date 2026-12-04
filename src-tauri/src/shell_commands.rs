//! Typed Tauri commands for Rust-backed Shell tab turns.

use std::sync::Arc;

use haruspex_core::shell::{ShellSendTurnRequest, ShellTurnAck, ShellTurnService};

#[tauri::command]
pub async fn shell_send_turn(
    service: tauri::State<'_, Arc<ShellTurnService>>,
    req: ShellSendTurnRequest,
) -> Result<ShellTurnAck, String> {
    service.send_turn(req, None)
}

#[tauri::command]
pub fn shell_cancel_turn(
    service: tauri::State<'_, Arc<ShellTurnService>>,
    session_id: String,
) -> Result<bool, String> {
    Ok(service.cancel_turn(&session_id))
}

#[tauri::command]
pub fn shell_steer_turn(
    service: tauri::State<'_, Arc<ShellTurnService>>,
    session_id: String,
    message: String,
) -> Result<bool, String> {
    Ok(service.steer_turn(&session_id, message))
}
