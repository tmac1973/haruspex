//! Typed Tauri commands for Rust-backed Code tab turns and subtasks.

use std::sync::Arc;

use haruspex_core::code::{
    CodeSendTurnRequest, CodeTurnAck, CodeTurnLive, CodeTurnOutcome, CodeTurnService,
};

use crate::webview_delegates::{DesktopTurnOptions, WebViewExternalToolDelegate};

#[tauri::command]
pub async fn code_send_turn(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, Arc<CodeTurnService>>,
    external: tauri::State<'_, Arc<WebViewExternalToolDelegate>>,
    req: CodeSendTurnRequest,
    desktop: Option<DesktopTurnOptions>,
) -> Result<CodeTurnAck, String> {
    let (external, host) = DesktopTurnOptions::for_turn(desktop, external.inner(), &window);
    service.send_turn_as_host(req, None, external, host)
}

#[tauri::command]
pub fn code_steer_turn(
    service: tauri::State<'_, Arc<CodeTurnService>>,
    session_id: String,
    message: String,
    images: Option<Vec<String>>,
    interrupts: Option<bool>,
) -> Result<bool, String> {
    Ok(service.steer_turn_with_images(
        &session_id,
        message,
        &images.unwrap_or_default(),
        interrupts.unwrap_or_default(),
    ))
}

#[tauri::command]
pub fn code_cancel_turn(
    service: tauri::State<'_, Arc<CodeTurnService>>,
    session_id: String,
) -> Result<bool, String> {
    Ok(service.cancel_turn(&session_id))
}

/// What the session's turn `turn_id`, or its latest, has left so far: its
/// messages and the files it changed. Read while the turn runs and after it
/// ends.
#[tauri::command]
pub fn code_turn_outcome(
    service: tauri::State<'_, Arc<CodeTurnService>>,
    session_id: String,
    turn_id: Option<String>,
) -> Result<Option<CodeTurnOutcome>, String> {
    Ok(match turn_id {
        Some(turn_id) => service.outcome_of(&session_id, &turn_id),
        None => service.turn_outcome(&session_id),
    })
}

/// The turn that runs in the session now, with what it has done so far, for
/// a window that didn't send it; null when none runs.
#[tauri::command]
pub async fn code_turn_live(
    service: tauri::State<'_, Arc<CodeTurnService>>,
    session_id: String,
) -> Result<Option<CodeTurnLive>, String> {
    Ok(service.turn_live(None, &session_id))
}

/// Take the notice that a background subtask has ended. False when another
/// window or browser has it, and gives the agent the turn.
#[tauri::command]
pub fn code_subtask_notice_take(
    service: tauri::State<'_, Arc<CodeTurnService>>,
    session_id: String,
    subtask_id: String,
) -> Result<bool, String> {
    Ok(service.take_subtask_notice(&session_id, &subtask_id))
}

/// A page follows a notice turn core started (or no longer does), so its
/// prompts go to the page. Only the server starts one; the app's window runs
/// its own.
#[tauri::command]
pub fn code_notice_follow(
    service: tauri::State<'_, Arc<CodeTurnService>>,
    session_id: String,
    turn_id: String,
    following: bool,
) -> Result<(), String> {
    service.follow_notice_turn(&session_id, &turn_id, following);
    Ok(())
}

#[tauri::command]
pub fn code_cancel_subtask(
    service: tauri::State<'_, Arc<CodeTurnService>>,
    subtask_id: String,
) -> Result<bool, String> {
    Ok(service.cancel_subtask(&subtask_id))
}

/// Which of `subtask_ids` still run: a saved card that says running but is
/// not among them was left by a quit.
#[tauri::command]
pub fn code_subtasks_live(
    service: tauri::State<'_, Arc<CodeTurnService>>,
    subtask_ids: Vec<String>,
) -> Result<Vec<String>, String> {
    Ok(service.live_subtasks(&subtask_ids))
}
