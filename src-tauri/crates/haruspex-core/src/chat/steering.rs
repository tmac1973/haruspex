//! Active chat turn tracking for mid-turn steering and cancellation across concurrent tabs.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio_util::sync::CancellationToken;

use crate::agent::{MessageContent, SteeringQueue};
use crate::sync_util::LockExt;

/// Why a turn is refused under an id another user's turn has.
pub(crate) const NOT_YOURS: &str = "That id is already in use.";

struct ActiveTurn {
    turn_id: String,
    /// The server user whose turn it is; None on a server with no users, on
    /// the desktop and in a guest's chat.
    user: Option<String>,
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
        Self::insert(
            &mut self.inner.lock_or_recover(),
            None,
            conversation_id,
            turn_id,
        )
    }

    /// [`Self::register`] for `user`. Refused while another user's turn runs
    /// under this id: it is theirs, and would be cancelled.
    pub fn register_for(
        &self,
        user: Option<&str>,
        conversation_id: &str,
        turn_id: String,
    ) -> Result<(CancellationToken, SteeringQueue), String> {
        let mut guard = self.inner.lock_or_recover();
        if guard
            .get(conversation_id)
            .is_some_and(|a| a.user.as_deref() != user)
        {
            return Err(NOT_YOURS.to_string());
        }
        Ok(Self::insert(&mut guard, user, conversation_id, turn_id))
    }

    /// Whether the turn running in the conversation is `user`'s.
    pub fn belongs_to(&self, user: Option<&str>, conversation_id: &str) -> bool {
        self.inner
            .lock_or_recover()
            .get(conversation_id)
            .is_some_and(|a| a.user.as_deref() == user)
    }

    /// The turn that runs in the conversation now, when it is `user`'s.
    pub fn turn_of(&self, user: Option<&str>, conversation_id: &str) -> Option<String> {
        let guard = self.inner.lock_or_recover();
        let active = guard.get(conversation_id)?;
        (active.user.as_deref() == user).then(|| active.turn_id.clone())
    }

    /// `user`'s running turns: each one's conversation and its id.
    pub fn of_user(&self, user: Option<&str>) -> Vec<(String, String)> {
        self.inner
            .lock_or_recover()
            .iter()
            .filter(|(_, a)| a.user.as_deref() == user)
            .map(|(conversation, a)| (conversation.clone(), a.turn_id.clone()))
            .collect()
    }

    fn insert(
        turns: &mut HashMap<String, ActiveTurn>,
        user: Option<&str>,
        conversation_id: &str,
        turn_id: String,
    ) -> (CancellationToken, SteeringQueue) {
        let cancel = CancellationToken::new();
        let steering = SteeringQueue::new();
        if let Some(prev) = turns.insert(
            conversation_id.to_string(),
            ActiveTurn {
                user: user.map(str::to_string),
                turn_id,
                cancel: cancel.clone(),
                steering: steering.clone(),
            },
        ) {
            prev.cancel.cancel();
        }
        (cancel, steering)
    }

    /// Give the running turn a message. One that `interrupts` was said over the
    /// reply ([`SteeringQueue::push_interrupting`]).
    pub fn steer(
        &self,
        conversation_id: &str,
        message: impl Into<MessageContent>,
        interrupts: bool,
    ) -> bool {
        let guard = self.inner.lock_or_recover();
        let Some(active) = guard.get(conversation_id) else {
            return false;
        };
        if interrupts {
            active.steering.push_interrupting(message);
        } else {
            active.steering.push(message);
        }
        true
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

    /// Cancel the running turn of every key `pick` takes. Returns how many.
    pub fn cancel_where(&self, pick: impl Fn(&str) -> bool) -> usize {
        let guard = self.inner.lock_or_recover();
        let mut n = 0;
        for (key, active) in guard.iter() {
            if pick(key) {
                active.cancel.cancel();
                n += 1;
            }
        }
        n
    }

    /// Whether a turn runs under any key `pick` takes.
    pub fn any_where(&self, pick: impl Fn(&str) -> bool) -> bool {
        self.inner.lock_or_recover().keys().any(|k| pick(k))
    }

    /// How many turns run now, under every key.
    pub fn len(&self) -> usize {
        self.inner.lock_or_recover().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether any turn is running in the conversation.
    pub fn has_turn(&self, conversation_id: &str) -> bool {
        self.inner.lock_or_recover().contains_key(conversation_id)
    }

    /// Whether `turn_id` is still the conversation's running turn.
    pub fn is_running(&self, conversation_id: &str, turn_id: &str) -> bool {
        self.inner
            .lock_or_recover()
            .get(conversation_id)
            .is_some_and(|a| a.turn_id == turn_id)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_running_turn_is_its_users_alone() {
        let active = ActiveChatTurns::new();
        let (cancel, _) = active.register_for(Some("ann"), "c1", "t1".into()).unwrap();
        assert!(active.belongs_to(Some("ann"), "c1"));
        assert!(!active.belongs_to(Some("bob"), "c1"));
        assert!(!active.belongs_to(None, "c1"));
        assert!(active.register_for(Some("bob"), "c1", "t2".into()).is_err());
        assert!(!cancel.is_cancelled());
        assert!(active.is_running("c1", "t1"));

        active.register_for(Some("ann"), "c1", "t3".into()).unwrap();
        assert!(cancel.is_cancelled(), "her own next turn replaces it");
        assert!(!active.belongs_to(Some("ann"), "c2"), "none runs there");

        assert_eq!(active.turn_of(Some("ann"), "c1").as_deref(), Some("t3"));
        assert_eq!(active.turn_of(Some("bob"), "c1"), None);
        let _ = active.register("c2", "t4".into());
        assert_eq!(active.of_user(Some("ann")), [("c1".into(), "t3".into())]);
        assert_eq!(active.of_user(None), [("c2".into(), "t4".into())]);
    }

    #[test]
    fn a_turn_runs_until_it_finishes_or_a_newer_one_replaces_it() {
        let active = ActiveChatTurns::new();
        assert!(active.is_empty());
        let _ = active.register("c1", "t1".into());
        assert_eq!(active.len(), 1);
        assert!(active.is_running("c1", "t1"));
        assert!(!active.is_running("c1", "t0"));
        assert!(!active.is_running("c2", "t1"));

        let _ = active.register("c1", "t2".into());
        assert!(!active.is_running("c1", "t1"));
        active.finish("c1", "t1");
        assert!(active.is_running("c1", "t2"));

        assert_eq!(active.len(), 1, "a replaced turn isn't counted twice");
        active.finish("c1", "t2");
        assert!(!active.is_running("c1", "t2"));
        assert!(active.is_empty());
    }
}
