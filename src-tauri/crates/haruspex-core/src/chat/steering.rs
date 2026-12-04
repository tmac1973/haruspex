//! Active chat turn tracking for mid-turn steering and cancellation across concurrent tabs.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio_util::sync::CancellationToken;

use crate::agent::{MessageContent, SteeringQueue};
use crate::sync_util::LockExt;

struct ActiveTurn {
    turn_id: String,
    cancel: CancellationToken,
    steering: SteeringQueue,
}

#[derive(Clone, Default)]
pub struct ActiveChatTurns {
    inner: Arc<Mutex<HashMap<String, ActiveTurn>>>,
}

impl ActiveChatTurns {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &self,
        conversation_id: &str,
        turn_id: String,
    ) -> (CancellationToken, SteeringQueue) {
        let cancel = CancellationToken::new();
        let steering = SteeringQueue::new();
        let mut guard = self.inner.lock_or_recover();
        if let Some(prev) = guard.insert(
            conversation_id.to_string(),
            ActiveTurn {
                turn_id,
                cancel: cancel.clone(),
                steering: steering.clone(),
            },
        ) {
            prev.cancel.cancel();
        }
        (cancel, steering)
    }

    pub fn steer(&self, conversation_id: &str, message: impl Into<MessageContent>) -> bool {
        let guard = self.inner.lock_or_recover();
        if let Some(active) = guard.get(conversation_id) {
            active.steering.push(message);
            true
        } else {
            false
        }
    }

    pub fn cancel(&self, conversation_id: &str) -> bool {
        let guard = self.inner.lock_or_recover();
        if let Some(active) = guard.get(conversation_id) {
            active.cancel.cancel();
            true
        } else {
            false
        }
    }

    pub fn finish(&self, conversation_id: &str, turn_id: &str) {
        let mut guard = self.inner.lock_or_recover();
        if guard
            .get(conversation_id)
            .map(|a| a.turn_id == turn_id)
            .unwrap_or(false)
        {
            guard.remove(conversation_id);
        }
    }
}
