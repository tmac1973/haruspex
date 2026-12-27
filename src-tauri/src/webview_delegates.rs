//! Desktop Tauri WebView adapters for [`ExternalToolDelegate`] and [`InteractionDelegate`].
//!
//! Emits typed `core://external-tool-request` and `core://interaction-request`
//! events to one Desktop window and awaits a `tokio::sync::oneshot` reply
//! resolved via `core_external_tool_reply` / `core_interaction_reply`, with
//! timeout, `CancellationToken` abort, and cleanup when that window closes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::oneshot;

use haruspex_core::agent::iteration::current_step_progress;
use haruspex_core::agent::step_progress::StepProgress;
use haruspex_core::agent::HostTurnOptions;
use haruspex_core::inference::{BackendOverride, CancellationToken};

use crate::sync_util::LockExt;
use haruspex_core::tools::{
    ApprovalDecision, ApprovalRequest, ExternalToolDelegate, FileConflictDecision,
    FileConflictRequest, InteractionDelegate, ModelImage, ReviewEditorRequest,
    ReviewEditorResponse, StepTask, ToolDefinition, ToolOutput, UserQuestionRequest,
    EXTERNAL_TOOL_NAMES, MEDIA_GEN_TOOL_NAMES,
};

/// How long a turn the WebView did not start waits for it to run a tool, and
/// how long any turn waits on an interaction.
/// How long a turn no window started (a remote one, a job) waits for a window
/// to run a tool for it. Such a caller cannot know the window is listening,
/// so it does not wait for ever. A turn a window started has no limit: its
/// tool may be waiting on the user.
const UNATTENDED_TOOL_TIMEOUT: Duration = Duration::from_secs(300);

/// The same, for the tools whose work takes long: rendering and generating
/// video, music, and transcribing.
const UNATTENDED_LONG_TOOL_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);

const LONG_TOOLS: &[&str] = &[
    "generate_video",
    "upscale_video",
    "generate_music",
    "edit_music",
    "video_render",
    "video_normalize",
    "video_transcribe",
    "video_captions",
];

fn unattended_timeout(tool_name: &str) -> Duration {
    if LONG_TOOLS.contains(&tool_name) {
        UNATTENDED_LONG_TOOL_TIMEOUT
    } else {
        UNATTENDED_TOOL_TIMEOUT
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalToolEventPayload {
    pub request_id: String,
    pub session_id: String,
    pub tool_name: String,
    pub args: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionEventPayload {
    pub request_id: String,
    pub kind: String,
    pub payload: Value,
}

/// What the WebView sends back for a tool it ran (`core_external_tool_reply`).
#[derive(Clone, Debug, Default)]
pub struct ExternalToolReply {
    pub ok: bool,
    pub content: String,
    /// Shown on the tool's step.
    pub images: Vec<String>,
    /// Handed to the model to look at.
    pub model_images: Vec<ModelImage>,
    /// The background task the tool started, whose card the step shows in
    /// every client and keeps when it's saved.
    pub task: Option<StepTask>,
    /// The user closed a question the tool asked: its dialog says that stops
    /// the turn, so the turn stops.
    pub stop_turn: bool,
}

/// The window a request for `session_id` goes to: the session's own detached
/// window when it has one (a Code session's `code-<id>`, a Shell's
/// `shell-<pty>`: a Shell turn's session is its PTY), otherwise the main
/// window. `None` when none is open. Every window listens, so a broadcast
/// would run a tool, or ask a question, once per open window.
fn window_for_session(app: &AppHandle, session_id: &str) -> Option<String> {
    [
        format!("code-{session_id}"),
        format!("shell-{session_id}"),
        "main".to_string(),
    ]
    .into_iter()
    .find(|label| app.get_webview_window(label).is_some())
}

/// What core gets for the window's answer.
fn reply_output(reply: ExternalToolReply) -> Result<ToolOutput, String> {
    if !reply.ok {
        return Err(reply.content);
    }
    Ok(ToolOutput {
        images: reply.images,
        model_images: reply.model_images,
        task: reply.task.map(Box::new),
        ..ToolOutput::ok(reply.content)
    })
}

/// A tool request the WebView has not answered yet.
struct PendingTool {
    reply: oneshot::Sender<Result<ToolOutput, String>>,
    /// The window asked to run it: when that window goes, so does the answer.
    window: String,
    /// Where its progress lines go: its step, when a model turn called it.
    progress: Option<StepProgress>,
    /// Stops the turn that called it.
    turn: CancellationToken,
}

impl PendingTool {
    fn answer(self, reply: ExternalToolReply) {
        if reply.stop_turn {
            self.turn.cancel();
        }
        let _ = self.reply.send(reply_output(reply));
    }
}

/// Runs tools in the Desktop WebView: emits `core://external-tool-request` to
/// one window and waits for its `core_external_tool_reply`.
pub struct WebViewExternalToolDelegate {
    app: AppHandle,
    pending: Arc<Mutex<HashMap<String, PendingTool>>>,
}

impl WebViewExternalToolDelegate {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            pending: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn resolve(&self, request_id: &str, reply: ExternalToolReply) -> bool {
        let Some(pending) = self.pending.lock_or_recover().remove(request_id) else {
            return false;
        };
        pending.answer(reply);
        true
    }

    /// Show a running request's progress line on its step. False when it
    /// is no longer waiting.
    pub fn progress(&self, request_id: &str, line: &str) -> bool {
        let progress = match self.pending.lock_or_recover().get(request_id) {
            Some(pending) => pending.progress.clone(),
            None => return false,
        };
        if let Some(progress) = progress {
            progress.report(line);
        }
        true
    }

    /// Fail every request still waiting, whichever window has it.
    pub fn clear_pending(&self, reason: &str) {
        let drained: Vec<_> = self.pending.lock_or_recover().drain().collect();
        for (_, pending) in drained {
            let _ = pending.reply.send(Err(reason.to_string()));
        }
    }

    /// Fail the requests `window` was asked to run: it closed, and nothing
    /// else will answer them.
    pub fn clear_pending_for_window(&self, window: &str) {
        let gone: Vec<PendingTool> = {
            let mut pending = self.pending.lock_or_recover();
            let ids: Vec<String> = pending
                .iter()
                .filter(|(_, p)| p.window == window)
                .map(|(id, _)| id.clone())
                .collect();
            ids.iter().filter_map(|id| pending.remove(id)).collect()
        };
        for pending in gone {
            let _ = pending
                .reply
                .send(Err("The window running this tool was closed".into()));
        }
    }

    /// Ask `window` to run `tool_name` and wait for its reply. `timeout` is
    /// for a caller that cannot know the window is listening; a turn the
    /// window itself started passes `None`, since a tool there may wait on the
    /// user for as long as they take.
    pub(crate) async fn run_in_window(
        &self,
        window: &str,
        call: ExternalToolEventPayload,
        cancel: CancellationToken,
        timeout: Option<Duration>,
    ) -> Result<ToolOutput, String> {
        let request_id = call.request_id.clone();
        let tool_name = call.tool_name.clone();
        let (tx, rx) = oneshot::channel();
        self.pending.lock_or_recover().insert(
            request_id.clone(),
            PendingTool {
                reply: tx,
                window: window.to_string(),
                progress: current_step_progress(),
                turn: cancel.clone(),
            },
        );
        if let Err(e) = self
            .app
            .emit_to(window, "core://external-tool-request", call)
        {
            self.pending.lock_or_recover().remove(&request_id);
            return Err(format!("Failed to emit external tool request: {e}"));
        }

        let timed_out = async {
            match timeout {
                Some(limit) => tokio::time::sleep(limit).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = cancel.cancelled() => {
                self.pending.lock_or_recover().remove(&request_id);
                // The tool is still running over there: tell it to stop.
                let _ = self.app.emit_to(
                    window,
                    "core://external-tool-cancel",
                    json!({ "requestId": request_id }),
                );
                Err("Cancelled".into())
            }
            _ = timed_out => {
                self.pending.lock_or_recover().remove(&request_id);
                Err(format!("External tool '{tool_name}' timed out"))
            }
            reply = rx => {
                reply.unwrap_or_else(|_| Err("External tool reply channel closed".into()))
            }
        }
    }
}

#[async_trait]
impl ExternalToolDelegate for WebViewExternalToolDelegate {
    fn supports(&self, tool_name: &str) -> bool {
        EXTERNAL_TOOL_NAMES.contains(&tool_name) || MEDIA_GEN_TOOL_NAMES.contains(&tool_name)
    }

    async fn execute(
        &self,
        session_id: &str,
        tool_name: &str,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput, String> {
        let Some(window) = window_for_session(&self.app, session_id) else {
            return Err(format!(
                "'{tool_name}' runs in the Haruspex window, which is closed"
            ));
        };
        let call = ExternalToolEventPayload {
            request_id: format!("ext-{}", uuid::Uuid::new_v4()),
            session_id: session_id.to_string(),
            tool_name: tool_name.to_string(),
            args,
        };
        let limit = unattended_timeout(tool_name);
        self.run_in_window(&window, call, cancel, Some(limit)).await
    }
}

/// The WebView as one turn sees it: the window that started the turn, and the
/// tools that window said it hosts for it (`src/lib/delegates/hostedTools.ts`).
/// Those are offered to the model with the WebView's own schemas and run in
/// that window; everything else behaves as the unbound delegate does.
pub struct TurnWebViewDelegate {
    webview: Arc<WebViewExternalToolDelegate>,
    window: String,
    hosted: Vec<ToolDefinition>,
}

/// What a Desktop window sends with a turn it starts: the `desktop` argument
/// of the `*_send_turn` commands. Only those commands read it, so none of it
/// can come from a remote client.
#[derive(Clone, Debug, Default, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DesktopTurnOptions {
    /// The tools the window hosts for the turn, with its own schemas
    /// (`src/lib/delegates/hostedTools.ts`).
    #[serde(default)]
    #[ts(type = "Array<unknown>")]
    pub hosted_tools: Vec<ToolDefinition>,
    /// The MCP tools the turn may use, by full name: what Settings → MCP
    /// servers allows this tab and session. Absent: every connected server's.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub mcp_tools: Option<Vec<String>>,
    /// The session's own model, when it has one.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub backend: Option<BackendOverride>,
}

impl DesktopTurnOptions {
    /// The turn's external delegate (`window`, and the tools it hosts) and
    /// what core takes on the host's word.
    pub fn for_turn(
        options: Option<Self>,
        webview: &Arc<WebViewExternalToolDelegate>,
        window: &tauri::WebviewWindow,
    ) -> (Option<Arc<dyn ExternalToolDelegate>>, HostTurnOptions) {
        let options = options.unwrap_or_default();
        let external: Arc<dyn ExternalToolDelegate> = Arc::new(TurnWebViewDelegate {
            webview: webview.clone(),
            window: window.label().to_string(),
            hosted: options.hosted_tools,
        });
        let host = HostTurnOptions {
            mcp_tools: options.mcp_tools.map(|names| names.into_iter().collect()),
            backend: options.backend,
            window: Some(window.label().to_string()),
            notice: false,
        };
        (Some(external), host)
    }
}

#[async_trait]
impl ExternalToolDelegate for TurnWebViewDelegate {
    fn supports(&self, tool_name: &str) -> bool {
        self.hosts(tool_name) || self.webview.supports(tool_name)
    }

    fn hosted_definitions(&self) -> Vec<ToolDefinition> {
        self.hosted.clone()
    }

    fn hosts(&self, tool_name: &str) -> bool {
        self.hosted.iter().any(|d| d.function.name == tool_name)
    }

    async fn execute(
        &self,
        session_id: &str,
        tool_name: &str,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput, String> {
        if self.webview.app.get_webview_window(&self.window).is_none() {
            return Err(format!(
                "'{tool_name}' runs in the window this turn started in, which is closed"
            ));
        }
        let call = ExternalToolEventPayload {
            request_id: format!("ext-{}", uuid::Uuid::new_v4()),
            session_id: session_id.to_string(),
            tool_name: tool_name.to_string(),
            args,
        };
        self.webview
            .run_in_window(&self.window, call, cancel, None)
            .await
    }
}

/// Tauri WebView adapter for interactive prompts, approvals, previews, review editors,
/// file conflicts, and job proposals.
/// A prompt a window is showing: where the answer goes, and which window
/// shows it, so the window closing fails the prompt at once.
struct PendingPrompt {
    reply: oneshot::Sender<Result<Value, String>>,
    window: String,
}

pub struct WebViewInteractionDelegate {
    app: AppHandle,
    pending: Arc<Mutex<HashMap<String, PendingPrompt>>>,
}

impl WebViewInteractionDelegate {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            pending: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn resolve(
        &self,
        request_id: &str,
        ok: bool,
        payload: Value,
        error: Option<String>,
    ) -> bool {
        let prompt = self.pending.lock_or_recover().remove(request_id);
        if let Some(prompt) = prompt {
            let res = if ok {
                Ok(payload)
            } else {
                Err(error.unwrap_or_else(|| "Interaction rejected".into()))
            };
            let _ = prompt.reply.send(res);
            true
        } else {
            false
        }
    }

    /// Fail every prompt still waiting, whichever window shows it.
    pub fn clear_pending(&self, reason: &str) {
        let drained: Vec<_> = self.pending.lock_or_recover().drain().collect();
        for (_, prompt) in drained {
            let _ = prompt.reply.send(Err(reason.to_string()));
        }
    }

    /// Fail the prompts `window` was showing: it closed, and nobody can
    /// answer them now.
    pub fn clear_pending_for_window(&self, window: &str) {
        let gone: Vec<PendingPrompt> = {
            let mut pending = self.pending.lock_or_recover();
            let ids: Vec<String> = pending
                .iter()
                .filter(|(_, p)| p.window == window)
                .map(|(id, _)| id.clone())
                .collect();
            ids.iter().filter_map(|id| pending.remove(id)).collect()
        };
        for prompt in gone {
            let _ = prompt
                .reply
                .send(Err("The window showing this prompt was closed".into()));
        }
    }

    /// Show a prompt in the session's window and wait for the answer. A
    /// person answers it, so it waits as long as they take: only the turn
    /// stopping, or the window closing, ends the wait.
    async fn round_trip(
        &self,
        kind: &str,
        payload: Value,
        cancel: CancellationToken,
    ) -> Result<Value, String> {
        let session_id = payload.get("session_id").and_then(|v| v.as_str());
        let Some(window) = window_for_session(&self.app, session_id.unwrap_or_default()) else {
            return Err("No Haruspex window is open to answer this".into());
        };
        let request_id = format!("int-{}", uuid::Uuid::new_v4());
        let (tx, rx) = oneshot::channel();
        self.pending.lock_or_recover().insert(
            request_id.clone(),
            PendingPrompt {
                reply: tx,
                window: window.clone(),
            },
        );
        let ev = InteractionEventPayload {
            request_id: request_id.clone(),
            kind: kind.to_string(),
            payload,
        };
        if let Err(e) = self.app.emit_to(&window, "core://interaction-request", ev) {
            self.pending.lock_or_recover().remove(&request_id);
            return Err(format!("Failed to emit interaction request: {e}"));
        }

        tokio::select! {
            _ = cancel.cancelled() => {
                self.pending.lock_or_recover().remove(&request_id);
                // The prompt is still on screen over there: take it down.
                let _ = self.app.emit_to(
                    &window,
                    "core://interaction-cancel",
                    json!({ "requestId": request_id }),
                );
                Err("Cancelled".into())
            }
            reply = rx => {
                reply.unwrap_or_else(|_| Err("Interaction reply channel closed".into()))
            }
        }
    }
}

#[async_trait]
impl InteractionDelegate for WebViewInteractionDelegate {
    fn can_answer(&self, session_id: &str) -> bool {
        window_for_session(&self.app, session_id).is_some()
    }

    /// The window's file editor (`editWorkdirFiles`).
    fn can_edit_files(&self) -> bool {
        true
    }

    async fn ask_user(
        &self,
        req: UserQuestionRequest,
        cancel: CancellationToken,
    ) -> Result<String, String> {
        let val = self.round_trip("ask_user", json!(req), cancel).await?;
        Ok(val
            .get("answer")
            .and_then(|v| v.as_str())
            .map(String::from)
            .unwrap_or_else(|| val.to_string()))
    }

    async fn request_approval(
        &self,
        req: ApprovalRequest,
        cancel: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        let val = self
            .round_trip("request_approval", json!(req), cancel)
            .await?;
        serde_json::from_value(val).map_err(|e| format!("Invalid approval reply: {e}"))
    }

    async fn request_checkpoint(
        &self,
        req: haruspex_core::tools::CheckpointRequest,
        cancel: CancellationToken,
    ) -> Result<haruspex_core::tools::CheckpointDecision, String> {
        let val = self
            .round_trip("request_checkpoint", json!(req), cancel)
            .await?;
        serde_json::from_value(val).map_err(|e| format!("Invalid checkpoint reply: {e}"))
    }

    async fn open_review_editor(
        &self,
        req: ReviewEditorRequest,
        cancel: CancellationToken,
    ) -> Result<ReviewEditorResponse, String> {
        let val = self
            .round_trip("open_review_editor", json!(req), cancel)
            .await?;
        serde_json::from_value(val).map_err(|e| format!("Invalid review editor reply: {e}"))
    }

    async fn resolve_file_conflict(
        &self,
        req: FileConflictRequest,
        cancel: CancellationToken,
    ) -> Result<FileConflictDecision, String> {
        let val = self
            .round_trip("resolve_file_conflict", json!(req), cancel)
            .await?;
        serde_json::from_value(val).map_err(|e| format!("Invalid file conflict reply: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_nobody_is_watching_gets_a_limit_that_fits_its_work() {
        assert_eq!(unattended_timeout("show_preview"), UNATTENDED_TOOL_TIMEOUT);
        assert_eq!(
            unattended_timeout("generate_image"),
            UNATTENDED_TOOL_TIMEOUT
        );
        for long in ["video_render", "generate_video", "generate_music"] {
            assert_eq!(unattended_timeout(long), UNATTENDED_LONG_TOOL_TIMEOUT);
        }
        assert!(UNATTENDED_LONG_TOOL_TIMEOUT > UNATTENDED_TOOL_TIMEOUT);
    }

    #[test]
    fn a_question_the_user_closed_stops_the_turn_and_a_failure_does_not() {
        for stop_turn in [true, false] {
            let turn = CancellationToken::new();
            let (reply, mut answered) = oneshot::channel();
            let pending = PendingTool {
                reply,
                window: "main".into(),
                progress: None,
                turn: turn.clone(),
            };
            pending.answer(ExternalToolReply {
                content: "Aborted".into(),
                stop_turn,
                ..ExternalToolReply::default()
            });
            assert_eq!(turn.is_cancelled(), stop_turn);
            assert_eq!(answered.try_recv().unwrap().unwrap_err(), "Aborted");
        }
    }

    #[test]
    fn a_background_task_the_window_started_goes_on_the_step() {
        let task = StepTask {
            task_id: "image-1".into(),
            label: "Drawing a lighthouse".into(),
        };
        let out = reply_output(ExternalToolReply {
            ok: true,
            content: "Started in the background (task image-1).".into(),
            task: Some(task.clone()),
            ..ExternalToolReply::default()
        })
        .unwrap();
        assert_eq!(out.task.as_deref(), Some(&task));

        let failed = reply_output(ExternalToolReply {
            ok: false,
            content: "no image backend".into(),
            task: Some(task),
            ..ExternalToolReply::default()
        });
        assert_eq!(failed.unwrap_err(), "no image backend");
    }
}
