//! Typed Tauri commands for Rust-backed Code tab turns and subtasks.

use std::sync::Arc;

use haruspex_core::code::{CodeSendTurnRequest, CodeTurnAck, CodeTurnService};

#[tauri::command]
pub async fn code_send_turn(
    service: tauri::State<'_, Arc<CodeTurnService>>,
    req: CodeSendTurnRequest,
) -> Result<CodeTurnAck, String> {
    service.send_turn(req, None, None)
}

#[tauri::command]
pub fn code_steer_turn(
    service: tauri::State<'_, Arc<CodeTurnService>>,
    session_id: String,
    message: String,
) -> Result<bool, String> {
    Ok(service.steer_turn(&session_id, message))
}

#[tauri::command]
pub fn code_cancel_turn(
    service: tauri::State<'_, Arc<CodeTurnService>>,
    session_id: String,
) -> Result<bool, String> {
    Ok(service.cancel_turn(&session_id))
}

#[tauri::command]
pub fn code_cancel_subtask(
    service: tauri::State<'_, Arc<CodeTurnService>>,
    subtask_id: String,
) -> Result<bool, String> {
    Ok(service.cancel_subtask(&subtask_id))
}
