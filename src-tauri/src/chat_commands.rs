//! Typed Tauri commands for Rust-backed Chat, Notebook chat, and WebView delegate replies.

use std::sync::Arc;

use serde_json::Value;

use haruspex_core::chat::{
    ChatSendTurnRequest, ChatTurnAck, ChatTurnLive, ChatTurnService, CoreEphemeralTurnRequest,
    CoreEphemeralTurnResponse,
};

use haruspex_core::events::CoreEvent;
use haruspex_core::http_api::WebInteractionDelegate;
use haruspex_core::tools::{ModelImage, StepTask};

use crate::host_tools::check3d::window_judge::WindowJudges;
use crate::webview_delegates::{
    DesktopTurnOptions, ExternalToolReply, WebViewExternalToolDelegate, WebViewInteractionDelegate,
};
use tauri::Manager;

#[tauri::command]
pub async fn chat_send_turn(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, Arc<ChatTurnService>>,
    external: tauri::State<'_, Arc<WebViewExternalToolDelegate>>,
    req: ChatSendTurnRequest,
    desktop: Option<DesktopTurnOptions>,
) -> Result<ChatTurnAck, String> {
    let (external, host) = DesktopTurnOptions::for_turn(desktop, external.inner(), &window);
    service.send_turn_as_host(req, None, external, host)
}

#[tauri::command]
pub fn chat_steer_turn(
    service: tauri::State<'_, Arc<ChatTurnService>>,
    conversation_id: String,
    message: String,
    images: Option<Vec<String>>,
    interrupts: Option<bool>,
) -> Result<bool, String> {
    Ok(service.steer_turn_with_images(
        &conversation_id,
        message,
        &images.unwrap_or_default(),
        interrupts.unwrap_or_default(),
    ))
}

#[tauri::command]
pub fn chat_cancel_turn(
    service: tauri::State<'_, Arc<ChatTurnService>>,
    conversation_id: String,
) -> Result<bool, String> {
    Ok(service.cancel_turn(&conversation_id))
}

#[tauri::command]
pub fn chat_turn_running(
    service: tauri::State<'_, Arc<ChatTurnService>>,
    conversation_id: String,
    turn_id: String,
) -> Result<bool, String> {
    Ok(service.turn_running(&conversation_id, &turn_id))
}

/// The turns that run now, in chats and notebooks.
#[tauri::command]
pub fn chat_turns_active(
    service: tauri::State<'_, Arc<ChatTurnService>>,
) -> Result<Vec<ChatTurnAck>, String> {
    Ok(service.turns_active(None))
}

/// The turn that runs in the conversation now, with what it has done so far,
/// for a page that didn't send it; null when none runs.
#[tauri::command]
pub fn chat_turn_live(
    service: tauri::State<'_, Arc<ChatTurnService>>,
    conversation_id: String,
) -> Result<Option<ChatTurnLive>, String> {
    Ok(service.turn_live(None, &conversation_id))
}

#[tauri::command]
pub async fn chat_compact(
    service: tauri::State<'_, Arc<ChatTurnService>>,
    conversation_id: String,
) -> Result<String, String> {
    service.compact_conversation(&conversation_id, None).await
}

#[tauri::command]
pub async fn core_ephemeral_turn(
    service: tauri::State<'_, Arc<ChatTurnService>>,
    req: CoreEphemeralTurnRequest,
) -> Result<CoreEphemeralTurnResponse, String> {
    service.run_ephemeral(req).await
}

/// Stop the one-shot turn started with `request_id` (a draft reply's Stop).
#[tauri::command]
pub fn core_ephemeral_cancel(
    service: tauri::State<'_, Arc<ChatTurnService>>,
    request_id: String,
) -> Result<bool, String> {
    Ok(service.cancel_ephemeral(&request_id))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn notebook_chat_send(
    window: tauri::WebviewWindow,
    service: tauri::State<'_, Arc<ChatTurnService>>,
    external: tauri::State<'_, Arc<WebViewExternalToolDelegate>>,
    notebook_id: String,
    content: String,
    spoken: Option<bool>,
    desktop: Option<DesktopTurnOptions>,
    remote: Option<bool>,
) -> Result<ChatTurnAck, String> {
    let (external, host) = DesktopTurnOptions::for_turn(desktop, external.inner(), &window);
    let remote = remote.unwrap_or(false);
    service.send_notebook_turn(
        &notebook_id,
        haruspex_core::chat::turn::NotebookMessage {
            content,
            spoken: spoken.unwrap_or(false),
        },
        None,
        external,
        host,
        haruspex_core::chat::turn::TurnCaller {
            remote,
            ..Default::default()
        },
    )
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn core_external_tool_reply(
    delegate: tauri::State<'_, Arc<WebViewExternalToolDelegate>>,
    request_id: String,
    ok: bool,
    content: String,
    images: Option<Vec<String>>,
    model_images: Option<Vec<ModelImage>>,
    task: Option<StepTask>,
    stop_turn: Option<bool>,
) -> Result<bool, String> {
    Ok(delegate.resolve(
        &request_id,
        ExternalToolReply {
            ok,
            content,
            images: images.unwrap_or_default(),
            model_images: model_images.unwrap_or_default(),
            task,
            stop_turn: stop_turn.unwrap_or(false),
        },
    ))
}

/// A line from a tool the window is running, for its step.
#[tauri::command]
pub fn core_external_tool_progress(
    delegate: tauri::State<'_, Arc<WebViewExternalToolDelegate>>,
    request_id: String,
    line: String,
) -> Result<bool, String> {
    Ok(delegate.progress(&request_id, &line))
}

/// A window's answer to one of its own turns' questions, or to one that a
/// browser's turn asks.
#[tauri::command]
pub fn core_interaction_reply(
    delegate: tauri::State<'_, Arc<WebViewInteractionDelegate>>,
    browsers: tauri::State<'_, WebInteractionDelegate>,
    request_id: String,
    ok: bool,
    payload: Value,
    error: Option<String>,
) -> Result<bool, String> {
    let answer = if ok {
        Ok(payload)
    } else {
        Err(error.unwrap_or_else(|| "Interaction rejected".into()))
    };
    Ok(delegate.resolve(&request_id, answer.clone()) || browsers.resolve(&request_id, answer))
}

/// What the turns of browsers still ask, for a window that has just opened.
#[tauri::command]
pub fn browser_prompts_open(
    browsers: tauri::State<'_, WebInteractionDelegate>,
) -> Result<Vec<CoreEvent>, String> {
    Ok(browsers.open_prompts())
}

/// A window is listening for tool and interaction requests
/// (`initWebviewExecutor`): attach the WebView delegates to `HaruspexCore`.
/// Only a listening window calls this, at launch and again when the main
/// window is opened from the tray, which detached them when it closed.
#[tauri::command]
pub fn core_attach_webview(
    window: tauri::WebviewWindow,
    core: tauri::State<'_, Arc<haruspex_core::HaruspexCore>>,
    external: tauri::State<'_, Arc<WebViewExternalToolDelegate>>,
    interaction: tauri::State<'_, Arc<WebViewInteractionDelegate>>,
) {
    core.set_external_delegate(Some(external.inner().clone()));
    core.set_desktop_interaction_delegate(Some(interaction.inner().clone()));
    // The main window also judges 3D models (`windowJudge.ts`), listening
    // before it attaches.
    if window.label() == "main" {
        if let Some(judges) = window.try_state::<Arc<WindowJudges>>() {
            judges.attach();
        }
    }
}

/// The main window's verdict on a 3D model (`core://model-judge-request`).
#[tauri::command]
pub fn model_judge_reply(
    judges: tauri::State<'_, Arc<WindowJudges>>,
    request_id: String,
    verdict: Value,
) -> Result<bool, String> {
    Ok(judges.resolve(&request_id, verdict))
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
    haruspex_core::services::home::build_home_snapshot(&core.scopes.local().db)
}

/// The subfolders of a host folder, for the folder picker a browser uses in
/// place of the native dialog. Registered here too so it has a typed wrapper.
#[tauri::command]
pub async fn host_folder_list(
    path: Option<String>,
    show_hidden: Option<bool>,
) -> Result<haruspex_core::services::HostFolderListing, String> {
    let args = haruspex_core::services::HostFolderListArgs { path, show_hidden };
    tauri::async_runtime::spawn_blocking(move || haruspex_core::services::list_host_folders(&args))
        .await
        .map_err(|e| e.to_string())?
}

/// Make a folder on the host, for the browser's folder picker. Registered
/// here too so it has a typed wrapper.
#[tauri::command]
pub async fn host_folder_create(parent: String, name: String) -> Result<String, String> {
    let args = haruspex_core::services::HostFolderCreateArgs { parent, name };
    tauri::async_runtime::spawn_blocking(move || haruspex_core::services::create_host_folder(&args))
        .await
        .map_err(|e| e.to_string())?
}
