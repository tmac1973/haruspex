//! Per-turn `WebInteractionDelegate` for HTTP/SSE web clients (Owner & Guest).
//!
//! Emits `CoreEvent::PromptRequest` onto `EventBus` (filtered to the client's
//! session on `/api/v1/events`) and resolves via `POST /api/v1/prompts/reply`,
//! never touching the Desktop window's delegate. The desktop's window hears
//! the event too: it shows the question, and answers it here
//! ([`WebInteractionDelegate::resolve`]).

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
    FileConflictRequest, InteractionDelegate, ReviewEditorRequest, ReviewEditorResponse,
    UserQuestionRequest,
};

/// A prompt waiting for its answer: the session that asked, what was asked
/// (the event), the user whose turn it is, and where the answer goes.
struct Pending {
    session_id: String,
    asked: CoreEvent,
    user: Option<Arc<str>>,
    tx: oneshot::Sender<Answer>,
}

/// What a client sends back: the answer, or why there is none (the user
/// closed the question, which stops the turn).
pub type Answer = Result<Value, String>;

/// The kind of a step-limit (or stuck) question.
const CHECKPOINT: &str = "request_checkpoint";

/// Whether `asked` is the step limit of a turn whose tab can ask it again.
/// Not a Shell turn's, which a page that doesn't run it would answer
/// (`leaveToAnotherPage` in `coreEventBridge.svelte.ts`).
fn is_open_checkpoint(asked: &CoreEvent) -> bool {
    let CoreEvent::PromptRequest { kind, payload, .. } = asked else {
        return false;
    };
    let turn = payload["turnId"].as_str().unwrap_or_default();
    kind == CHECKPOINT && !turn.starts_with("shell-turn-")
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
        answer: Answer,
    ) -> Result<bool, axum::http::StatusCode> {
        let guard = self.pending.lock_or_recover();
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
        drop(guard);
        Ok(self.resolve(prompt_id, answer))
    }

    /// Resolve a pending prompt without asking who answers: for the desktop's
    /// own window, whose user may answer whatever this computer's turns ask.
    /// The first answer counts, and every client is told. False when it was
    /// answered already, or withdrawn.
    pub fn resolve(&self, prompt_id: &str, answer: Answer) -> bool {
        let Some(pending) = self.pending.lock_or_recover().remove(prompt_id) else {
            return false;
        };
        let _ = pending.tx.send(answer);
        self.bus
            .for_user(pending.user.as_deref())
            .publish(CoreEvent::PromptResolved {
                session_id: pending.session_id,
                prompt_id: prompt_id.to_string(),
            });
        true
    }

    /// Every question that still waits, for a desktop window that opens after
    /// it was asked.
    pub fn open_prompts(&self) -> Vec<CoreEvent> {
        let pending = self.pending.lock_or_recover();
        pending.values().map(|p| p.asked.clone()).collect()
    }

    /// The step-limit questions that still wait, with the user each is for. A
    /// page asks one only where its turn shows, so the page that was asked may
    /// have closed without an answer: the event stream asks the next to come.
    pub fn open_checkpoints(&self) -> Vec<(Option<String>, CoreEvent)> {
        let pending = self.pending.lock_or_recover();
        pending
            .values()
            .filter(|p| is_open_checkpoint(&p.asked))
            .map(|p| (p.user.as_deref().map(str::to_string), p.asked.clone()))
            .collect()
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
        let asked = CoreEvent::PromptRequest {
            session_id: session_id.to_string(),
            prompt_id: prompt_id.clone(),
            kind: kind.to_string(),
            payload,
        };
        self.pending.lock_or_recover().insert(
            prompt_id.clone(),
            Pending {
                session_id: session_id.to_string(),
                asked: asked.clone(),
                user: self.user.clone(),
                tx,
            },
        );

        self.bus.publish(asked);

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
            .ask_web(&req.session_id, CHECKPOINT, json!(req), cancel)
            .await?;
        serde_json::from_value(val).map_err(|e| format!("Invalid checkpoint reply: {e}"))
    }

    /// A skill or an `AGENTS.md` the model wants to save, shown whole. A page
    /// has no editor for a job's own files (`can_edit_files`).
    async fn open_review_editor(
        &self,
        req: ReviewEditorRequest,
        cancel: CancellationToken,
    ) -> Result<ReviewEditorResponse, String> {
        if req.kind != "skill" {
            return Err("a browser page has no editor for these files".into());
        }
        let val = self
            .ask_web(&req.session_id, "open_review_editor", json!(req), cancel)
            .await?;
        serde_json::from_value(val).map_err(|e| format!("Invalid review reply: {e}"))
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

    #[tokio::test]
    async fn a_step_limit_question_is_open_until_it_is_answered() {
        let shared = WebInteractionDelegate::new(EventBus::new(16));
        let ask = |turn: &'static str, kind: &'static str| {
            let asker = shared.for_user(Some("ann"));
            tokio::spawn(async move {
                asker
                    .ask_web(
                        "s1",
                        kind,
                        json!({ "turnId": turn }),
                        CancellationToken::new(),
                    )
                    .await
            })
        };
        let limit = ask("turn-1", CHECKPOINT);
        ask("turn-1", "ask_user");
        ask("shell-turn-1", CHECKPOINT);
        while shared.pending.lock_or_recover().len() < 3 {
            tokio::task::yield_now().await;
        }

        let open = shared.open_checkpoints();
        let [(
            user,
            CoreEvent::PromptRequest {
                prompt_id, payload, ..
            },
        )] = &open[..]
        else {
            panic!("expected the chat's step limit alone, got {open:?}");
        };
        assert_eq!(user.as_deref(), Some("ann"));
        assert_eq!(payload["turnId"], "turn-1");

        shared
            .resolve_for_role(prompt_id, &owner(Some("ann")), Ok(json!("yes")))
            .unwrap();
        assert_eq!(limit.await.unwrap(), Ok(json!("yes")));
        assert!(shared.open_checkpoints().is_empty());
    }

    /// The page's answer is the review's: the text as the user left it, or
    /// why they said no.
    #[tokio::test]
    async fn a_page_reviews_what_the_model_wants_to_save() {
        for answer in [
            json!({ "accepted": true, "payload": { "text": "edited" } }),
            json!({ "accepted": false, "payload": { "reason": "too long" } }),
        ] {
            let bus = EventBus::new(16);
            let mut events = bus.subscribe();
            let delegate = WebInteractionDelegate::new(bus);
            let asking = {
                let delegate = delegate.clone();
                let request = ReviewEditorRequest {
                    session_id: "s1".into(),
                    kind: "skill".into(),
                    payload: json!({ "name": "tidy", "text": "draft" }),
                };
                tokio::spawn(async move {
                    delegate
                        .open_review_editor(request, CancellationToken::new())
                        .await
                })
            };
            let asked = events.recv().await.expect("the prompt is published");
            let CoreEvent::PromptRequest {
                prompt_id,
                kind,
                payload,
                ..
            } = asked.event
            else {
                panic!("expected the prompt, got {:?}", asked.event);
            };
            assert_eq!(kind, "open_review_editor");
            assert_eq!(payload["payload"]["text"], "draft");

            delegate
                .resolve_for_role(&prompt_id, &owner(None), Ok(answer.clone()))
                .unwrap();
            assert_eq!(json!(asking.await.unwrap().unwrap()), answer);
        }
    }

    /// A job's "Edit here" opens its files in the window's editor: a page is
    /// not asked for what it can't show.
    #[tokio::test]
    async fn a_page_is_not_asked_to_edit_a_jobs_files() {
        let delegate = WebInteractionDelegate::new(EventBus::new(16));
        let request = ReviewEditorRequest {
            session_id: "s1".into(),
            kind: "workdir_files".into(),
            payload: json!({ "files": ["plan.md"] }),
        };
        let out = delegate
            .open_review_editor(request, CancellationToken::new())
            .await;
        assert!(out.is_err());
        assert!(delegate.pending.lock_or_recover().is_empty());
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
            shared.resolve_for_role(&prompt_id, &owner(Some("bob")), Ok(json!("no"))),
            Err(axum::http::StatusCode::FORBIDDEN)
        );
        assert_eq!(
            shared.resolve_for_role(&prompt_id, &owner(Some("ann")), Ok(json!("yes"))),
            Ok(true)
        );
        assert_eq!(asking.await.unwrap(), Ok(json!("yes")));
        let resolved = events.recv().await.expect("the answer is published");
        assert_eq!(resolved.user_id.as_deref(), Some("ann"));
    }

    #[tokio::test]
    async fn the_desktops_window_sees_what_is_open_and_the_first_answer_counts() {
        let bus = EventBus::new(16);
        let mut events = bus.subscribe();
        let delegate = WebInteractionDelegate::new(bus);
        let asker = delegate.clone();
        let asking = tokio::spawn(async move {
            asker
                .ask_web("s1", "ask_user", json!({}), CancellationToken::new())
                .await
        });
        let asked = events.recv().await.expect("the prompt is published").event;
        let CoreEvent::PromptRequest { prompt_id, .. } = &asked else {
            panic!("expected the prompt, got {asked:?}");
        };
        assert_eq!(json!(delegate.open_prompts()), json!([asked]));

        assert!(delegate.resolve(prompt_id, Ok(json!("here"))));
        let told = events.recv().await.expect("the answer is published").event;
        assert!(matches!(told, CoreEvent::PromptResolved { prompt_id: p, .. } if p == *prompt_id));
        assert_eq!(
            delegate.resolve_for_role(prompt_id, &owner(None), Ok(json!("there"))),
            Ok(false)
        );
        assert_eq!(asking.await.unwrap(), Ok(json!("here")));
        assert!(delegate.open_prompts().is_empty());
    }
}
