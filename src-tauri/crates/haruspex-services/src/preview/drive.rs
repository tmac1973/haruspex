//! Driving a previewed page, for the Code tab's `preview_read` and
//! `preview_act`.
//!
//! The bridge script (`bridge.js`) in a page the preview window frames asks
//! `GET /<token>/.haruspex/next` for the agent's next action. The server
//! holds the request until there is one or [`POLL`] passes. The script does
//! it in the page and posts what happened to `POST /<token>/.haruspex/reply`.
//! Nothing on the HTTP side can queue an action: only
//! [`super::PreviewServer::act`] does, from inside the app.
//!
//! Only the newest poll may take an action. A page that has just navigated
//! away can leave its request open for a moment, and it must not swallow
//! the action meant for the page that replaced it.
//!
//! The replies are the page's, so they're no more trusted than the page is:
//! the tools hand them to the model as the page's content.

use crate::sync_util::LockExt;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::{oneshot, Notify};

/// Where the script asks for the next action.
pub(super) const NEXT_PATH: &str = ".haruspex/next";
/// Where it posts what happened.
pub(super) const REPLY_PATH: &str = ".haruspex/reply";
/// How long one request for the next action is held open.
pub(super) const POLL: Duration = Duration::from_secs(20);
/// The largest reply the server reads.
pub(super) const MAX_BODY: usize = 256 * 1024;

/// The actions a page takes.
pub const ACTIONS: &[&str] = &["read", "click", "type", "press", "select", "scroll"];

/// One thing to do in the page.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
pub struct PageAction {
    /// One of [`ACTIONS`].
    pub action: String,
    /// The element, as `preview_read` named it (`e4`).
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// What `type` enters, or the option `select` picks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The key `press` presses (`Enter`, `Escape`, `ArrowDown`…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Where `scroll` goes: `top`, `bottom`, `up` or `down`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// After `type`, press Enter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit: Option<bool>,
}

impl PageAction {
    /// Why the page can't take this action, if it can't.
    pub fn check(&self) -> Result<(), String> {
        if !ACTIONS.contains(&self.action.as_str()) {
            return Err(format!(
                "Unknown action \"{}\": use one of {}.",
                self.action,
                ACTIONS.join(", ")
            ));
        }
        let needs_ref = matches!(self.action.as_str(), "click" | "type" | "select");
        if needs_ref && self.target.as_deref().unwrap_or("").is_empty() {
            return Err(format!(
                "\"{}\" needs a ref: call preview_read and pass one of its [e…] refs.",
                self.action
            ));
        }
        if matches!(self.action.as_str(), "type" | "select") && self.text.is_none() {
            return Err(format!("\"{}\" needs text.", self.action));
        }
        if self.action == "press" && self.key.as_deref().unwrap_or("").is_empty() {
            return Err("\"press\" needs a key, such as Enter or Escape.".into());
        }
        if self.action == "scroll"
            && self.target.is_none()
            && !matches!(self.to.as_deref(), Some("top" | "bottom" | "up" | "down"))
        {
            return Err("\"scroll\" needs a ref, or to: top, bottom, up or down.".into());
        }
        if self.text.as_ref().is_some_and(|t| t.len() > 20_000) {
            return Err("The text is too long: 20,000 characters at most.".into());
        }
        Ok(())
    }
}

/// What the page said it did.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct PageReply {
    /// The action worked.
    #[serde(default)]
    pub ok: bool,
    /// What happened, or the page's text for `read`.
    #[serde(default)]
    pub text: String,
    /// The page started to leave as a result.
    #[serde(default)]
    pub navigating: bool,
}

#[derive(Deserialize)]
struct Incoming {
    id: u64,
    #[serde(flatten)]
    reply: PageReply,
}

/// One session's actions, between the app and the page.
#[derive(Default)]
pub(super) struct Channel {
    state: Mutex<ChannelState>,
    /// An action was queued, or a newer poll arrived.
    wake: Notify,
}

#[derive(Default)]
struct ChannelState {
    seq: u64,
    /// The action no page has taken yet, as the JSON a poll answers with.
    next: Option<(u64, String)>,
    /// Who waits for each action's reply.
    waiting: HashMap<u64, oneshot::Sender<PageReply>>,
    /// The newest poll's number.
    poller: u64,
}

impl Channel {
    /// Queue `action` for the page; the receiver gets its reply.
    pub(super) fn send(&self, action: &PageAction) -> (u64, oneshot::Receiver<PageReply>) {
        let (tx, rx) = oneshot::channel();
        let id = {
            let mut st = self.state.lock_or_recover();
            st.seq += 1;
            let id = st.seq;
            let mut json = serde_json::to_value(action).unwrap_or_default();
            json["id"] = id.into();
            st.next = Some((id, json.to_string()));
            st.waiting.insert(id, tx);
            id
        };
        self.wake.notify_waiters();
        (id, rx)
    }

    /// Give up on `id`. True when a page had already taken it.
    pub(super) fn cancel(&self, id: u64) -> bool {
        let mut st = self.state.lock_or_recover();
        st.waiting.remove(&id);
        if st.next.as_ref().is_some_and(|(n, _)| *n == id) {
            st.next = None;
            return false;
        }
        true
    }

    /// The next action for the page that asks, once there is one, or `None`
    /// after `wait` or once a newer poll has arrived.
    pub(super) async fn next(&self, wait: Duration) -> Option<String> {
        let me = {
            let mut st = self.state.lock_or_recover();
            st.poller += 1;
            st.poller
        };
        // Older polls give way.
        self.wake.notify_waiters();
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let woken = self.wake.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();
            {
                let mut st = self.state.lock_or_recover();
                if st.poller != me {
                    return None;
                }
                if let Some((_, json)) = st.next.take() {
                    return Some(json);
                }
            }
            if tokio::time::timeout_at(deadline, woken).await.is_err() {
                return None;
            }
        }
    }

    /// Take the page's reply. False when it doesn't parse.
    pub(super) fn reply(&self, body: &[u8]) -> bool {
        let Ok(m) = serde_json::from_slice::<Incoming>(body) else {
            return false;
        };
        if let Some(tx) = self.state.lock_or_recover().waiting.remove(&m.id) {
            let _ = tx.send(m.reply);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn click(r: &str) -> PageAction {
        PageAction {
            action: "click".into(),
            target: Some(r.into()),
            ..Default::default()
        }
    }

    #[test]
    fn actions_are_checked_before_they_reach_the_page() {
        assert!(click("e1").check().is_ok());
        assert!(PageAction {
            action: "read".into(),
            ..Default::default()
        }
        .check()
        .is_ok());
        assert!(click("").check().unwrap_err().contains("needs a ref"));
        let bad = PageAction {
            action: "drag".into(),
            ..Default::default()
        };
        assert!(bad.check().unwrap_err().contains("Unknown action"));
        let typing = PageAction {
            action: "type".into(),
            target: Some("e2".into()),
            ..Default::default()
        };
        assert!(typing.check().unwrap_err().contains("needs text"));
        let scroll = PageAction {
            action: "scroll".into(),
            to: Some("sideways".into()),
            ..Default::default()
        };
        assert!(scroll.check().is_err());
        let scroll = PageAction {
            action: "scroll".into(),
            to: Some("bottom".into()),
            ..Default::default()
        };
        assert!(scroll.check().is_ok());
        let press = PageAction {
            action: "press".into(),
            ..Default::default()
        };
        assert!(press.check().unwrap_err().contains("needs a key"));
    }

    #[test]
    fn the_page_gets_the_action_with_its_id_and_ref() {
        let ch = Channel::default();
        let (id, _rx) = ch.send(&click("e4"));
        let json = ch.state.lock().unwrap().next.clone().unwrap().1;
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["id"], id);
        assert_eq!(v["ref"], "e4");
        assert_eq!(v["action"], "click");
        assert!(v.get("text").is_none());
    }

    #[tokio::test]
    async fn a_waiting_poll_takes_the_action_and_the_reply_comes_back() {
        let ch = Arc::new(Channel::default());
        let poll = tokio::spawn({
            let ch = ch.clone();
            async move { ch.next(Duration::from_secs(5)).await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (id, rx) = ch.send(&click("e1"));
        let got = poll.await.unwrap().unwrap();
        assert!(got.contains(&format!("\"id\":{id}")));
        let body = format!(r#"{{"id":{id},"ok":true,"text":"Clicked.","navigating":true}}"#);
        assert!(ch.reply(body.as_bytes()));
        let reply = rx.await.unwrap();
        assert!(reply.ok && reply.navigating);
        assert_eq!(reply.text, "Clicked.");
        assert!(!ch.reply(b"not json"));
    }

    #[tokio::test]
    async fn an_action_queued_before_the_poll_waits_for_it() {
        let ch = Channel::default();
        let (_id, _rx) = ch.send(&click("e1"));
        assert!(ch.next(Duration::from_millis(100)).await.is_some());
        assert!(ch.next(Duration::from_millis(50)).await.is_none());
    }

    #[tokio::test]
    async fn only_the_newest_poll_takes_an_action() {
        let ch = Arc::new(Channel::default());
        let old = tokio::spawn({
            let ch = ch.clone();
            async move { ch.next(Duration::from_secs(5)).await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let new = tokio::spawn({
            let ch = ch.clone();
            async move { ch.next(Duration::from_secs(5)).await }
        });
        // The old poll gives way as soon as the new one arrives.
        assert_eq!(old.await.unwrap(), None);
        let (_id, _rx) = ch.send(&click("e1"));
        assert!(new.await.unwrap().is_some());
    }

    #[test]
    fn cancelling_says_whether_a_page_had_taken_the_action() {
        let ch = Channel::default();
        let (id, _rx) = ch.send(&click("e1"));
        assert!(!ch.cancel(id));
        assert!(ch.state.lock().unwrap().next.is_none());
        let (id, _rx) = ch.send(&click("e1"));
        ch.state.lock().unwrap().next = None;
        assert!(ch.cancel(id));
    }
}
