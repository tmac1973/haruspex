//! Per-turn `WebInteractionDelegate` for HTTP/SSE web clients (Owner & Guest).
//!
//! Emits `CoreEvent::PromptRequest` onto `EventBus` (filtered to the client's
//! session on `/api/v1/events`) and resolves via `POST /api/v1/prompts/reply`,
//! never touching the Desktop window's delegate.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::events::{CoreEvent, EventBus};
use crate::sync_util::LockExt;
use crate::tools::{ApprovalDecision, ApprovalRequest, InteractionDelegate, UserQuestionRequest};

const PROMPT_TIMEOUT: Duration = Duration::from_secs(300);

type PendingPrompts = Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>>;

/// Manages pending web-client interactive prompts for `/api/v1/prompts/reply`.
#[derive(Clone)]
pub struct WebInteractionDelegate {
    bus: EventBus,
    pending: PendingPrompts,
}

impl WebInteractionDelegate {
    pub fn new(bus: EventBus) -> Self {
        Self {
            bus,
            pending: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Resolve a pending prompt by `prompt_id` from `POST /api/v1/prompts/reply`.
    pub fn resolve(&self, prompt_id: &str, session_id: &str, payload: Value) -> bool {
        let tx = self.pending.lock_or_recover().remove(prompt_id);
        if let Some(tx) = tx {
            let _ = tx.send(Ok(payload));
            self.bus.publish(CoreEvent::PromptResolved {
                session_id: session_id.to_string(),
                prompt_id: prompt_id.to_string(),
            });
            true
        } else {
            false
        }
    }

    async fn ask_web(
        &self,
        session_id: &str,
        kind: &str,
        payload: Value,
        cancel: CancellationToken,
    ) -> Result<Value, String> {
        let prompt_id = format!("web-prompt-{}", uuid::Uuid::new_v4());
        let (tx, rx) = oneshot::channel();
        self.pending.lock_or_recover().insert(prompt_id.clone(), tx);

        self.bus.publish(CoreEvent::PromptRequest {
            session_id: session_id.to_string(),
            prompt_id: prompt_id.clone(),
            kind: kind.to_string(),
            payload,
        });

        tokio::select! {
            _ = cancel.cancelled() => {
                self.pending.lock_or_recover().remove(&prompt_id);
                Err("Cancelled".into())
            }
            _ = tokio::time::sleep(PROMPT_TIMEOUT) => {
                self.pending.lock_or_recover().remove(&prompt_id);
                Err(format!("Web prompt '{kind}' timed out"))
            }
            res = rx => {
                res.unwrap_or_else(|_| Err("Prompt channel closed".into()))
            }
        }
    }
}

#[async_trait]
impl InteractionDelegate for WebInteractionDelegate {
    async fn ask_user(
        &self,
        req: UserQuestionRequest,
        cancel: CancellationToken,
    ) -> Result<String, String> {
        let val = self
            .ask_web(&req.session_id, "ask_user", json!(req), cancel)
            .await?;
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
            .ask_web(&req.session_id, "request_approval", json!(req), cancel)
            .await?;
        serde_json::from_value(val).map_err(|e| format!("Invalid approval reply: {e}"))
    }
}
