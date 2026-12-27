//! `/api/v1/events` SSE stream with role-based event filtering and `Last-Event-ID` resync.
//!
//! A signed-in user gets their own events and the instance's (which carry no
//! user: settings, downloads, resyncs), never another user's. Events are
//! stamped where they are published (`EventBus::for_user`, through each
//! user's `scope::UserScope`).
//!
//! A stream ends when the server stops or its access does ([`StreamAccess`]);
//! a browser then connects again, and is refused if it may no longer.

use std::convert::Infallible;

use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::stream::Stream;
use tokio::sync::watch;

use crate::access::AccessWatch;
use crate::events::{CoreEvent, EventBus, EventReceiver};
use crate::http_api::auth::Role;

/// True if `event`, stamped with `user` (the user whose work it is), is
/// permitted to be delivered to a client with `role`.
pub fn event_visible_to(event: &CoreEvent, user: Option<&str>, role: &Role) -> bool {
    match role {
        Role::Owner {
            user_id: Some(me), ..
        } => user.is_none_or(|whose| whose == me),
        Role::Owner { user_id: None, .. } => true,
        Role::Guest {
            conversation_id, ..
        } => match event {
            CoreEvent::TokenDelta { session_id, .. }
            | CoreEvent::ReasoningDelta { session_id, .. }
            | CoreEvent::ToolRoundStart { session_id, .. }
            | CoreEvent::ToolStep { session_id, .. }
            | CoreEvent::Nudge { session_id, .. }
            | CoreEvent::SteeringTaken { session_id, .. }
            | CoreEvent::PromptRequest { session_id, .. }
            | CoreEvent::PromptResolved { session_id, .. }
            | CoreEvent::TurnComplete { session_id, .. }
            | CoreEvent::TurnError { session_id, .. }
            | CoreEvent::UsageUpdate { session_id, .. }
            | CoreEvent::ContextManaged { session_id, .. }
            | CoreEvent::SubtaskUpdate { session_id, .. } => session_id == conversation_id,
            CoreEvent::ResyncRequired { .. } => true,
            CoreEvent::JobProgress { .. }
            | CoreEvent::DownloadProgress { .. }
            | CoreEvent::SettingsChanged { .. }
            | CoreEvent::NotebookChanged { .. }
            | CoreEvent::MemoryChanged {}
            | CoreEvent::CodeSessionRenamed { .. }
            | CoreEvent::CodeSessionTurn { .. }
            | CoreEvent::CodePrChanged { .. }
            | CoreEvent::CodePrEvent { .. }
            | CoreEvent::TaskChanged { .. }
            | CoreEvent::ShellOutput { .. }
            | CoreEvent::ShellExit { .. } => false,
        },
    }
}

/// Whether a terminal's output or exit, stamped with `user` (whose terminal
/// it is), may reach `role`. Anyone who may use the server's own shell sees
/// its terminals. A user without that (a sandboxed or host account shell
/// from Settings → Users) sees only the terminals they opened, never the
/// server's own: [`event_visible_to`] already keeps other users' out.
fn terminal_visible_to(user: Option<&str>, role: &Role) -> bool {
    role.may_use_shell() || user.is_some_and(|whose| role.user_id() == Some(whose))
}

/// What keeps an open stream open, and what ends it.
pub struct StreamAccess {
    /// Started before the request was let in.
    pub watch: AccessWatch,
    /// The session cookie it came with, if it had one.
    pub token: Option<String>,
    /// What the request would be let in as now; `None` ends the stream.
    pub role_now: Box<dyn FnMut() -> Option<Role> + Send>,
    /// Turns true when the server stops, which ends the stream.
    pub stopping: Option<watch::Receiver<bool>>,
}

/// Build an SSE stream over `bus` filtered by `role`, emitting an immediate
/// `resync` event unless the client's `last_event_id` is the current sequence of
/// this run of Haruspex. `db` checks whether `CoreEvent::ShellOutput`/`ShellExit`
/// may be streamed. The stream ends when `access` does.
pub fn event_stream(
    bus: EventBus,
    role: Role,
    last_event_id: Option<&str>,
    db: Option<std::sync::Arc<crate::db::InstanceDb>>,
    access: StreamAccess,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = bus.subscribe();
    let current = bus.last_seq();
    let behind = last_event_id.is_some_and(|id| id != bus.event_id(current));
    // Both carry an id: a page that connects again before any event says
    // where it was, and learns what it missed.
    let id = bus.event_id(current);
    let first = if behind {
        Event::default()
            .event("resync")
            .id(id)
            .data(format!(r#"{{"lastSeq":{current}}}"#))
    } else {
        Event::default()
            .event("ready")
            .id(id)
            .data(r#"{"type":"ready"}"#)
    };

    let stream = async_stream(Streaming {
        first: Some(first),
        rx,
        bus,
        role,
        db,
        access,
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

/// An open stream's state between events.
struct Streaming {
    /// `ready` or `resync`, until it is sent.
    first: Option<Event>,
    rx: EventReceiver,
    bus: EventBus,
    role: Role,
    db: Option<std::sync::Arc<crate::db::InstanceDb>>,
    access: StreamAccess,
}

/// Wait until the server stops; for ever when nothing says it does.
pub(crate) async fn stopped(stopping: &mut Option<watch::Receiver<bool>>) {
    match stopping {
        // An error is the server gone without a word.
        Some(rx) => {
            let _ = rx.wait_for(|stop| *stop).await;
        }
        None => std::future::pending().await,
    }
}

fn remote_shell_enabled(db: &Option<std::sync::Arc<crate::db::InstanceDb>>) -> bool {
    let Some(db) = db else {
        return false;
    };
    crate::settings::get_section_value(db, crate::settings::SettingsSection::Remote)
        .ok()
        .flatten()
        .and_then(|v| {
            v.get("ownerApiAllowShell")
                .and_then(serde_json::Value::as_bool)
        })
        .unwrap_or(false)
}

fn async_stream(state: Streaming) -> impl Stream<Item = Result<Event, Infallible>> {
    futures_util::stream::unfold(state, |mut s| async move {
        if let Some(first) = s.first.take() {
            return Some((Ok(first), s));
        }
        loop {
            // In this order: nothing published after access ended is sent.
            let next = tokio::select! {
                biased;
                () = stopped(&mut s.access.stopping) => return None,
                () = s.access.watch.ended(s.access.token.as_deref(), || {
                    match (s.access.role_now)() {
                        // Perhaps with other permissions: they count from here.
                        Some(role) => {
                            s.role = role;
                            true
                        }
                        None => false,
                    }
                }) => return None,
                next = s.rx.recv() => next?,
            };
            if !event_visible_to(&next.event, next.user_id.as_deref(), &s.role) {
                continue;
            }
            if matches!(
                next.event,
                CoreEvent::ShellOutput { .. } | CoreEvent::ShellExit { .. }
            ) && (!terminal_visible_to(next.user_id.as_deref(), &s.role)
                || !remote_shell_enabled(&s.db))
            {
                continue;
            }
            let ev_name = if matches!(next.event, CoreEvent::ResyncRequired { .. }) {
                "resync"
            } else {
                "core-event"
            };
            let data = serde_json::to_string(&next).unwrap_or_else(|_| "{}".into());
            let ev = Event::default()
                .event(ev_name)
                .id(s.bus.event_id(next.seq))
                .data(data);
            return Some((Ok(ev), s));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_background_task_reaches_the_owner_and_no_guest() {
        let ev = CoreEvent::TaskChanged {
            task: serde_json::json!({ "id": "t1", "owner": "chat:c1" }),
        };
        assert!(event_visible_to(&ev, None, &Role::owner_all()));
        let guest = Role::Guest {
            conversation_id: "c1".into(),
            allowed_tools: vec![],
            guest_id: None,
            name: None,
        };
        assert!(!event_visible_to(&ev, None, &guest));
    }

    #[test]
    fn a_user_gets_their_own_events_and_the_instances_but_no_one_elses() {
        let turn = CoreEvent::TokenDelta {
            session_id: "c1".into(),
            turn_id: "t1".into(),
            delta: "hi".into(),
            provisional: false,
        };
        let settings = CoreEvent::SettingsChanged {
            section: "ui".into(),
        };
        let ann = Role::Owner {
            scopes: crate::http_api::auth::OwnerScopes::ALL,
            device_id: None,
            user_id: Some("ann".into()),
        };
        assert!(event_visible_to(&turn, Some("ann"), &ann));
        assert!(!event_visible_to(&turn, Some("bob"), &ann));
        assert!(event_visible_to(&settings, None, &ann));
        // The desktop's owner, and a server's own token, are no one in
        // particular and get everything.
        assert!(event_visible_to(&turn, Some("bob"), &Role::owner_all()));
    }

    #[test]
    fn a_user_without_the_servers_shell_sees_their_own_terminal_only() {
        let bob = Role::Owner {
            scopes: crate::http_api::auth::OwnerScopes {
                admin: false,
                settings: false,
                ..crate::http_api::auth::OwnerScopes::ALL
            },
            device_id: None,
            user_id: Some("bob".into()),
        };
        assert!(!bob.may_use_shell());
        // A sandboxed terminal bob opened is his.
        assert!(terminal_visible_to(Some("bob"), &bob));
        // The server's own terminals, and anyone else's, are not.
        assert!(!terminal_visible_to(None, &bob));
        assert!(!terminal_visible_to(Some("ann"), &bob));
        // An admin, or a server with no users, sees the server's terminals.
        assert!(terminal_visible_to(None, &Role::owner_all()));
        let guest = Role::Guest {
            conversation_id: "c1".into(),
            allowed_tools: vec![],
            guest_id: None,
            name: None,
        };
        assert!(!terminal_visible_to(None, &guest));
    }
}
