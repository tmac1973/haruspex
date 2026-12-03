//! Typed Tauri commands for Rust-backed Chat, Notebook chat, and WebView delegate replies.

use std::sync::Arc;

use serde_json::Value;

use haruspex_core::chat::{ChatSendTurnRequest, ChatTurnAck, ChatTurnService};

use crate::webview_delegates::{WebViewExternalToolDelegate, WebViewInteractionDelegate};

#[tauri::command]
pub fn chat_send_turn(
    service: tauri::State<'_, Arc<ChatTurnService>>,
    req: ChatSendTurnRequest,
) -> Result<ChatTurnAck, String> {
    service.send_turn(req, None, None)
}

#[tauri::command]
pub fn chat_steer_turn(
    service: tauri::State<'_, Arc<ChatTurnService>>,
    conversation_id: String,
    message: String,
) -> Result<bool, String> {
    Ok(service.steer_turn(&conversation_id, message))
}

#[tauri::command]
pub fn chat_cancel_turn(
    service: tauri::State<'_, Arc<ChatTurnService>>,
    conversation_id: String,
) -> Result<bool, String> {
    Ok(service.cancel_turn(&conversation_id))
}

#[tauri::command]
pub async fn chat_compact(
    service: tauri::State<'_, Arc<ChatTurnService>>,
    conversation_id: String,
) -> Result<String, String> {
    service.compact_conversation(&conversation_id).await
}

#[tauri::command]
pub fn notebook_chat_send(
    service: tauri::State<'_, Arc<ChatTurnService>>,
    notebook_id: String,
    content: String,
) -> Result<ChatTurnAck, String> {
    service.send_notebook_turn(&notebook_id, content, None, None)
}

#[tauri::command]
pub fn core_external_tool_reply(
    delegate: tauri::State<'_, Arc<WebViewExternalToolDelegate>>,
    request_id: String,
    ok: bool,
    content: String,
    images: Option<Vec<String>>,
) -> Result<bool, String> {
    Ok(delegate.resolve(&request_id, ok, content, images.unwrap_or_default()))
}

#[tauri::command]
pub fn core_interaction_reply(
    delegate: tauri::State<'_, Arc<WebViewInteractionDelegate>>,
    request_id: String,
    ok: bool,
    payload: Value,
    error: Option<String>,
) -> Result<bool, String> {
    Ok(delegate.resolve(&request_id, ok, payload, error))
}
