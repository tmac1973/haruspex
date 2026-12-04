//! Typed Tauri commands for Rust-backed Chat, Notebook chat, and WebView delegate replies.

use std::sync::Arc;

use serde_json::Value;

use haruspex_core::chat::{
    ChatSendTurnRequest, ChatTurnAck, ChatTurnService, CoreEphemeralTurnRequest,
    CoreEphemeralTurnResponse,
};

use crate::webview_delegates::{WebViewExternalToolDelegate, WebViewInteractionDelegate};

#[tauri::command]
pub async fn chat_send_turn(
    service: tauri::State<'_, Arc<ChatTurnService>>,
    external: tauri::State<'_, Arc<WebViewExternalToolDelegate>>,
    req: ChatSendTurnRequest,
) -> Result<ChatTurnAck, String> {
    service.send_turn(req, None, Some(external.inner().clone()))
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
pub async fn core_ephemeral_turn(
    service: tauri::State<'_, Arc<ChatTurnService>>,
    req: CoreEphemeralTurnRequest,
) -> Result<CoreEphemeralTurnResponse, String> {
    service.run_ephemeral(req).await
}

#[tauri::command]
pub async fn notebook_chat_send(
    service: tauri::State<'_, Arc<ChatTurnService>>,
    external: tauri::State<'_, Arc<WebViewExternalToolDelegate>>,
    notebook_id: String,
    content: String,
) -> Result<ChatTurnAck, String> {
    service.send_notebook_turn(&notebook_id, content, None, Some(external.inner().clone()))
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

/// Give `HaruspexCore` the main window's tool and prompt delegates.
///
/// The window's destruction takes them away (see `lib.rs`), and its page
/// gives them back with [`core_attach_webview`] once it is listening for
/// requests: attaching any earlier would send a request to a page that is
/// still loading.
fn attach_webview_delegates<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    use tauri::Manager;
    let Some(core) = app.try_state::<Arc<haruspex_core::HaruspexCore>>() else {
        return;
    };
    if let Some(ext) = app.try_state::<Arc<crate::webview_delegates::WebViewExternalToolDelegate>>()
    {
        core.set_external_delegate(Some(ext.inner().clone()));
    }
    if let Some(inter) =
        app.try_state::<Arc<crate::webview_delegates::WebViewInteractionDelegate>>()
    {
        core.set_desktop_interaction_delegate(Some(inter.inner().clone()));
    }
}

/// Called by a page once it listens for delegate requests. Only the main
/// window's page answers them, so only it attaches.
#[tauri::command]
pub fn core_attach_webview(app: tauri::AppHandle, window: tauri::WebviewWindow) {
    if window.label() == "main" {
        attach_webview_delegates(&app);
    }
}

#[tauri::command]
pub async fn core_run_python(
    core: tauri::State<'_, Arc<haruspex_core::HaruspexCore>>,
    session_id: String,
    code: String,
    workdir: Option<String>,
    timeout_secs: Option<u64>,
    allow_network: Option<bool>,
) -> Result<haruspex_core::tools::native::python::PythonExecutionResult, String> {
    let req = haruspex_core::tools::native::python::PythonExecutionRequest {
        session_id,
        code,
        workdir,
        timeout_secs,
        allow_network: allow_network.unwrap_or(false),
        net_mode: None,
    };
    core.run_python(req).await
}

#[tauri::command]
pub async fn core_reset_python(
    core: tauri::State<'_, Arc<haruspex_core::HaruspexCore>>,
    session_id: String,
) -> Result<(), String> {
    core.python.reset_session(&session_id).await
}

#[tauri::command]
pub fn home_snapshot(
    core: tauri::State<'_, Arc<haruspex_core::HaruspexCore>>,
) -> Result<haruspex_core::services::home::HomeDashboardSnapshot, String> {
    haruspex_core::services::home::build_home_snapshot(&core.db)
}
