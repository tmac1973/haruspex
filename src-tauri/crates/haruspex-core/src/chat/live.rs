//! A running Chat or Notebook turn, for a page that comes to it after it
//! started: one that was reloaded, or opened on another device. The page
//! learns which turns run ([`ChatTurnService::turns_active`]), reads what one
//! has done so far ([`ChatTurnService::turn_live`]) and follows the stream
//! from there, as a Code session's pages do (`code::live`). Core saves the
//! answer itself, so nothing here waits for a page.

use serde::Serialize;

use crate::chat::{ChatTurnAck, ChatTurnService};
use crate::events::CoreEvent;

/// A running turn, for a page that didn't send it.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurnLive {
    pub turn_id: String,
    /// What it has published so far, joined up, with the prompts it still
    /// waits for.
    pub events: Vec<CoreEvent>,
    /// The number of the last event in `events`: the stream's later ones go
    /// on from there.
    #[ts(type = "number")]
    pub seq: u64,
}

impl ChatTurnService {
    /// `user`'s turns that run now, in chats and notebooks.
    pub fn turns_active(&self, user: Option<&str>) -> Vec<ChatTurnAck> {
        self.active_turns()
            .of_user(user)
            .into_iter()
            .map(|(conversation_id, turn_id)| ChatTurnAck {
                conversation_id,
                turn_id,
            })
            .collect()
    }

    /// `user`'s turn that runs in the conversation now, or None.
    pub fn turn_live(&self, user: Option<&str>, conversation_id: &str) -> Option<ChatTurnLive> {
        let turn_id = self.active_turns().turn_of(user, conversation_id)?;
        let events = &self.core().scopes.get(user).ok()?.events;
        let (events, seq) = events.tape(conversation_id, &turn_id)?;
        Some(ChatTurnLive {
            turn_id,
            events,
            seq,
        })
    }
}
