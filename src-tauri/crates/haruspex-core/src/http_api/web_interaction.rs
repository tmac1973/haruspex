//! Per-turn `WebInteractionDelegate` for HTTP/SSE web clients (Owner & Guest).
//!
//! Emits `CoreEvent::PromptRequest` onto `EventBus` (filtered to the client's
//! session on `/api/v1/events`) and resolves via `POST /api/v1/prompts/reply`,
//! never touching the Desktop window's delegate.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::events::{CoreEvent, EventBus};
use crate::sync_util::LockExt;
use crate::tools::{
    ApprovalDecision, ApprovalRequest, CheckpointDecision, CheckpointRequest, FileConflictDecision,
    FileConflictRequest, InteractionDelegate, UserQuestionRequest,
};

/// A prompt waiting for its answer: the session that asked, the user whose
/// turn it is, and where the answer goes.
struct Pending {
    session_id: String,
    user: Option<Arc<str>>,
    tx: oneshot::Sender<Result<Value, String>>,
}

type PendingPrompts = Arc<Mutex<HashMap<String, Pending>>>;

/// Manages pending web-client interactive prompts for `/api/v1/prompts/reply`.
/// Each turn gets the handle of the user it runs for ([`Self::for_user`]):
/// its prompts reach only that user's clients, and only they may answer.
#[derive(Clone)]
pub struct WebInteractionDelegate {
    bus: EventBus,
    pending: PendingPrompts,
    user: Option<Arc<str>>,
}

impl WebInteractionDelegate {
    pub fn new(bus: EventBus) -> Self {
        Self {
            bus,
            pending: Arc::new(Mutex::new(HashMap::new())),
            user: None,
        }
    }

    /// The handle for `user`'s turns, sharing the pending prompts.
    pub fn for_user(&self, user: Option<&str>) -> Self {
        Self {
            bus: self.bus.for_user(user),
            pending: self.pending.clone(),
            user: user.map(Arc::from),
        }
    }

    /// Resolve a pending prompt by `prompt_id` from `POST /api/v1/prompts/reply`,
    /// verifying that `role` may answer it: a guest only in their own
    /// conversation, a signed-in user only in their own turns.
    pub fn resolve_for_role(
        &self,
        prompt_id: &str,
        role: &crate::http_api::auth::Role,
        payload: Value,
    ) -> Result<bool, axum::http::StatusCode> {
        let mut guard = self.pending.lock_or_recover();
        let Some(pending) = guard.get(prompt_id) else {
            return Ok(false);
        };
        if !role.can_answer_prompt(&pending.session_id) {
            return Err(axum::http::StatusCode::FORBIDDEN);
        }
        if let (Some(answering), true) = (role.user_id(), role.is_owner()) {
            if pending.user.as_deref() != Some(answering) {
                return Err(axum::http::StatusCode::FORBIDDEN);
            }
        }
        let Some(pending) = guard.remove(prompt_id) else {
            return Ok(false);
        };
        drop(guard);
        let _ = pending.tx.send(Ok(payload));
        self.bus
            .for_user(pending.user.as_deref())
            .publish(CoreEvent::PromptResolved {
                session_id: pending.session_id,
                prompt_id: prompt_id.to_string(),
            });
        Ok(true)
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
        self.pending.lock_or_recover().insert(
            prompt_id.clone(),
            Pending {
                session_id: session_id.to_string(),
                user: self.user.clone(),
                tx,
            },
        );

        self.bus.publish(CoreEvent::PromptRequest {
            session_id: session_id.to_string(),
            prompt_id: prompt_id.clone(),
            kind: kind.to_string(),
            payload,
        });

        // A person answers it, so it waits as long as they take. Only the
        // turn stopping ends the wait, and then the clients take it down.
        tokio::select! {
            _ = cancel.cancelled() => {
                self.pending.lock_or_recover().remove(&prompt_id);
                self.bus.publish(CoreEvent::PromptResolved {
                    session_id: session_id.to_string(),
                    prompt_id,
                });
                Err("Cancelled".into())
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

    async fn request_checkpoint(
        &self,
        req: CheckpointRequest,
        cancel: CancellationToken,
    ) -> Result<CheckpointDecision, String> {
        let val = self
            .ask_web(&req.session_id, "request_checkpoint", json!(req), cancel)
            .await?;
        serde_json::from_value(val).map_err(|e| format!("Invalid checkpoint reply: {e}"))
    }

    async fn resolve_file_conflict(
        &self,
        req: FileConflictRequest,
        cancel: CancellationToken,
    ) -> Result<FileConflictDecision, String> {
        let val = self
            .ask_web(&req.session_id, "resolve_file_conflict", json!(req), cancel)
            .await?;
        serde_json::from_value(val).map_err(|e| format!("Invalid file conflict reply: {e}"))
    }
}

/// The prompts handle for a turn `role` starts: a signed-in user's own, and
/// otherwise the user whose scope such a turn runs in (`UserScopes::local`,
/// the first admin on a server with users), so no prompt goes to everyone.
pub(crate) fn interaction_for(
    state: &crate::http_api::routes::HttpApiState,
    role: &crate::http_api::auth::Role,
) -> WebInteractionDelegate {
    let own = role.is_owner().then(|| role.user_id()).flatten();
    match own {
        Some(user) => state.web_interaction.for_user(Some(user)),
        None => {
            let local = state.core.scopes.local();
            state.web_interaction.for_user(local.user_id())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A person answers a prompt, so it has no limit of its own; the turn
    /// stopping is what ends it, and the clients are told to take it down.
    #[tokio::test]
    async fn a_stopped_turn_withdraws_its_prompt_from_the_clients() {
        let bus = EventBus::new(16);
        let mut events = bus.subscribe();
        let delegate = WebInteractionDelegate::new(bus);
        let cancel = CancellationToken::new();
        let asking = {
            let delegate = delegate.clone();
            let cancel = cancel.clone();
            tokio::spawn(async move { delegate.ask_web("s1", "ask_user", json!({}), cancel).await })
        };
        let asked = events.recv().await.expect("the prompt is published");
        let CoreEvent::PromptRequest { prompt_id, .. } = asked.event else {
            panic!("expected the prompt, got {:?}", asked.event);
        };
        assert!(!asking.is_finished());

        cancel.cancel();
        assert_eq!(asking.await.unwrap(), Err("Cancelled".to_string()));
        assert!(delegate.pending.lock_or_recover().is_empty());
        let withdrawn = events.recv().await.expect("the withdrawal is published");
        match withdrawn.event {
            CoreEvent::PromptResolved {
                session_id,
                prompt_id: resolved,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(resolved, prompt_id);
            }
            other => panic!("expected the prompt to be withdrawn, got {other:?}"),
        }
    }

    fn owner(user: Option<&str>) -> crate::http_api::auth::Role {
        crate::http_api::auth::Role::Owner {
            scopes: crate::http_api::auth::OwnerScopes::ALL,
            device_id: None,
            user_id: user.map(str::to_string),
        }
    }

    #[tokio::test]
    async fn only_the_user_whose_turn_asked_may_answer() {
        let bus = EventBus::new(16);
        let mut events = bus.subscribe();
        let shared = WebInteractionDelegate::new(bus);
        let anns = shared.for_user(Some("ann"));
        let asking = tokio::spawn(async move {
            anns.ask_web("s1", "ask_user", json!({}), CancellationToken::new())
                .await
        });
        let asked = events.recv().await.expect("the prompt is published");
        assert_eq!(asked.user_id.as_deref(), Some("ann"));
        let CoreEvent::PromptRequest { prompt_id, .. } = asked.event else {
            panic!("expected the prompt, got {:?}", asked.event);
        };

        assert_eq!(
            shared.resolve_for_role(&prompt_id, &owner(Some("bob")), json!("no")),
            Err(axum::http::StatusCode::FORBIDDEN)
        );
        assert_eq!(
            shared.resolve_for_role(&prompt_id, &owner(Some("ann")), json!("yes")),
            Ok(true)
        );
        assert_eq!(asking.await.unwrap(), Ok(json!("yes")));
        let resolved = events.recv().await.expect("the answer is published");
        assert_eq!(resolved.user_id.as_deref(), Some("ann"));
    }
}
