//! Desktop Tauri WebView adapters for [`ExternalToolDelegate`] and [`InteractionDelegate`].
//!
//! Emits typed `core://external-tool-request` and `core://interaction-request`
//! events to the Desktop WebView and awaits a `tokio::sync::oneshot` reply
//! resolved via `core_external_tool_reply` / `core_interaction_reply`, with
//! timeout, `CancellationToken` abort, and cleanup on window destruction.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::oneshot;

use haruspex_core::inference::CancellationToken;

use crate::sync_util::LockExt;
use haruspex_core::tools::{
    ApprovalDecision, ApprovalRequest, ExternalToolDelegate, FileConflictDecision,
    FileConflictRequest, InteractionDelegate, JobProposalRequest, PreviewRequest,
    ReviewEditorRequest, ReviewEditorResponse, ToolOutput, UserQuestionRequest,
    EXTERNAL_TOOL_NAMES, MEDIA_GEN_TOOL_NAMES,
};

const DELEGATE_TIMEOUT: Duration = Duration::from_secs(300);

type PendingMap<T> = Arc<Mutex<HashMap<String, oneshot::Sender<Result<T, String>>>>>;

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

/// Tauri WebView adapter for `run_python`, `reset_python`, `build_pptx`, `build_docx`, `build_odt`, `render_3d_preview`.
pub struct WebViewExternalToolDelegate {
    app: AppHandle,
    pending: PendingMap<ToolOutput>,
}

impl WebViewExternalToolDelegate {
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
        content: String,
        images: Vec<String>,
    ) -> bool {
        let tx = self.pending.lock_or_recover().remove(request_id);
        if let Some(tx) = tx {
            let res = if ok {
                Ok(ToolOutput {
                    content,
                    is_error: false,
                    images,
                    fetched_image_urls: Vec::new(),
                    is_blocked_web_read: false,
                })
            } else {
                Err(content)
            };
            let _ = tx.send(res);
            true
        } else {
            false
        }
    }

    pub fn clear_pending(&self, reason: &str) {
        let drained: Vec<_> = self.pending.lock_or_recover().drain().collect();
        for (_, tx) in drained {
            let _ = tx.send(Err(reason.to_string()));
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
        let request_id = format!("ext-{}", uuid::Uuid::new_v4());
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock_or_recover()
            .insert(request_id.clone(), tx);

        let payload = ExternalToolEventPayload {
            request_id: request_id.clone(),
            session_id: session_id.to_string(),
            tool_name: tool_name.to_string(),
            args,
        };
        if let Err(e) = self.app.emit("core://external-tool-request", payload) {
            self.pending.lock_or_recover().remove(&request_id);
            return Err(format!("Failed to emit external tool request: {e}"));
        }

        let res = tokio::select! {
            _ = cancel.cancelled() => {
                self.pending.lock_or_recover().remove(&request_id);
                Err("Cancelled".into())
            }
            _ = tokio::time::sleep(DELEGATE_TIMEOUT) => {
                self.pending.lock_or_recover().remove(&request_id);
                Err(format!("External tool '{tool_name}' timed out"))
            }
            reply = rx => {
                reply.unwrap_or_else(|_| Err("External tool reply channel closed".into()))
            }
        };
        res
    }
}

/// Tauri WebView adapter for interactive prompts, approvals, previews, review editors,
/// file conflicts, and job proposals.
pub struct WebViewInteractionDelegate {
    app: AppHandle,
    pending: PendingMap<Value>,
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
        let tx = self.pending.lock_or_recover().remove(request_id);
        if let Some(tx) = tx {
            let res = if ok {
                Ok(payload)
            } else {
                Err(error.unwrap_or_else(|| "Interaction rejected".into()))
            };
            let _ = tx.send(res);
            true
        } else {
            false
        }
    }

    pub fn clear_pending(&self, reason: &str) {
        let drained: Vec<_> = self.pending.lock_or_recover().drain().collect();
        for (_, tx) in drained {
            let _ = tx.send(Err(reason.to_string()));
        }
    }

    async fn round_trip(
        &self,
        kind: &str,
        payload: Value,
        cancel: CancellationToken,
    ) -> Result<Value, String> {
        let request_id = format!("int-{}", uuid::Uuid::new_v4());
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock_or_recover()
            .insert(request_id.clone(), tx);

        let target_window = payload
            .get("session_id")
            .and_then(|v| v.as_str())
            .and_then(|sid| {
                let detached = format!("code-{sid}");
                if self.app.get_webview_window(&detached).is_some() {
                    Some(detached)
                } else {
                    None
                }
            })
            .or_else(|| {
                if self.app.get_webview_window("main").is_some() {
                    Some("main".into())
                } else {
                    None
                }
            });
        let ev = InteractionEventPayload {
            request_id: request_id.clone(),
            kind: kind.to_string(),
            payload,
        };
        let emit_res = match target_window {
            Some(label) => self.app.emit_to(label, "core://interaction-request", ev),
            None => self.app.emit("core://interaction-request", ev),
        };
        if let Err(e) = emit_res {
            self.pending.lock_or_recover().remove(&request_id);
            return Err(format!("Failed to emit interaction request: {e}"));
        }

        tokio::select! {
            _ = cancel.cancelled() => {
                self.pending.lock_or_recover().remove(&request_id);
                Err("Cancelled".into())
            }
            _ = tokio::time::sleep(DELEGATE_TIMEOUT) => {
                self.pending.lock_or_recover().remove(&request_id);
                Err(format!("Interaction '{kind}' timed out"))
            }
            reply = rx => {
                reply.unwrap_or_else(|_| Err("Interaction reply channel closed".into()))
            }
        }
    }
}

#[async_trait]
impl InteractionDelegate for WebViewInteractionDelegate {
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

    async fn show_preview(&self, req: PreviewRequest) -> Result<(), String> {
        let ev = InteractionEventPayload {
            request_id: format!("prev-{}", uuid::Uuid::new_v4()),
            kind: "show_preview".into(),
            payload: json!(req),
        };
        self.app
            .emit("core://interaction-request", ev)
            .map_err(|e| format!("Failed to emit preview request: {e}"))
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

    async fn propose_job(
        &self,
        req: JobProposalRequest,
        cancel: CancellationToken,
    ) -> Result<bool, String> {
        let val = self.round_trip("propose_job", json!(req), cancel).await?;
        Ok(val
            .get("accepted")
            .and_then(|v| v.as_bool())
            .unwrap_or(false))
    }
}
