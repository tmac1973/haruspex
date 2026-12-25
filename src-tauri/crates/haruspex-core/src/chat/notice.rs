//! A Chat turn no page started: the one that tells a chat a background task
//! it started has ended. Core runs it like any Chat turn, which saves the
//! notice and the answer into the conversation and says so on the event bus
//! (`TurnComplete`), so every page that has the chat open reads it again
//! (`src/lib/stores/chat/liveSync.ts`). No device takes the notice.

use std::collections::HashSet;

use crate::agent::stored::encode_stored_message_content;
use crate::agent::{CommandReach, HostTurnOptions};
use crate::chat::turn::{ChatSendTurnRequest, ChatTurnService, TurnExtras};
use crate::notice_turn::NoticeEnd;

/// What a notice turn may do: the tools its turn could not use, where its
/// commands ran, and the tools it was held to (a guest's), as the turn that
/// started the task had them.
#[derive(Clone, Debug, Default)]
pub struct NoticePolicy {
    pub denied_tools: HashSet<String>,
    pub reach: CommandReach,
    pub allowlist: Option<Vec<String>>,
}

impl ChatTurnService {
    /// Run a turn in `conversation_id` that opens with `body` (and
    /// `images`, data URLs), as `user`, held to `policy`. Waits for it to
    /// end. A try that saved the notice but failed (no model running) is
    /// tried again without saving it twice; once the chat has moved on past
    /// it, it counts as given.
    pub async fn run_notice_turn(
        &self,
        user: Option<&str>,
        conversation_id: &str,
        body: String,
        images: Vec<String>,
        policy: NoticePolicy,
    ) -> NoticeEnd {
        let scope = match self.core().scopes.get(user) {
            Ok(scope) => scope,
            Err(e) => return NoticeEnd::Gone(e),
        };
        let (folder, notebook) = match scope.db.conversation_folder(conversation_id) {
            Ok(found) => found,
            Err(e) => return NoticeEnd::Gone(e),
        };
        if notebook {
            // Its turns need the notebook's own context (`send_notebook_turn`).
            return NoticeEnd::Gone("a notebook's chat".into());
        }
        if self.conversation_busy(conversation_id) {
            return NoticeEnd::Busy;
        }
        let stored = encode_stored_message_content(&body, &images);
        if let Ok(conv) = scope.db.get_conversation(conversation_id) {
            let is_notice = |content: &str| content == stored || content == body;
            let last_is_notice = conv
                .messages
                .last()
                .is_some_and(|m| m.role == "user" && is_notice(&m.content));
            let given = conv
                .messages
                .iter()
                .any(|m| m.role == "user" && is_notice(&m.content));
            if given && !last_is_notice {
                return NoticeEnd::Saved;
            }
        }
        let workdir = match folder {
            Some(raw) => match self.core().folder_for(user, &raw) {
                Ok(path) => Some(path.to_string_lossy().into_owned()),
                Err(e) => return NoticeEnd::Gone(e),
            },
            None => None,
        };
        let req = ChatSendTurnRequest {
            conversation_id: conversation_id.to_string(),
            content: body,
            workdir,
            thinking_enabled: None,
            reasoning_effort: None,
            custom_instructions: None,
            images: (!images.is_empty()).then_some(images),
            max_iterations: None,
            deep_research: None,
            spoken: None,
            user_id: user.map(str::to_string),
            denied_tools: policy.denied_tools,
            command_reach: policy.reach,
        };
        let (done, outcome) = tokio::sync::oneshot::channel();
        // No page is there to answer a question: core's headless delegate
        // declines one.
        if let Err(e) = self.start_turn_with(
            req,
            policy.allowlist,
            HostTurnOptions::default(),
            TurnExtras {
                done: Some(done),
                step_limit: None,
            },
        ) {
            return NoticeEnd::Failed(e);
        }
        match outcome.await {
            Ok(Ok(_)) => NoticeEnd::Saved,
            // Stopped by whoever had the chat open: heard.
            Ok(Err(e)) if e.to_lowercase().contains("cancel") => NoticeEnd::Saved,
            Ok(Err(e)) => NoticeEnd::Failed(e),
            Err(_) => NoticeEnd::Failed("the turn ended without saying how".into()),
        }
    }
}
