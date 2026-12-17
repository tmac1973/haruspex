//! `/api/v1/events` SSE stream with role-based event filtering and `Last-Event-ID` resync.
//!
//! A signed-in user gets their own events and the instance's (which carry no
//! user: settings, downloads, resyncs), never another user's. Events are
//! stamped where they are published (`EventBus::for_user`, through each
//! user's `scope::UserScope`).

use std::convert::Infallible;

use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::stream::Stream;

use crate::events::{CoreEvent, EventBus};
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

/// Build an SSE stream over `bus` filtered by `role`, emitting an immediate
/// `resync` event if the client's `last_event_id` is behind the current sequence.
/// `shell_allowed` checks whether `CoreEvent::ShellOutput`/`ShellExit` may be streamed.
pub fn event_stream(
    bus: EventBus,
    role: Role,
    last_event_id: Option<u64>,
    db: Option<std::sync::Arc<crate::db::InstanceDb>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = bus.subscribe();
    let current = bus.last_seq();
    let needs_initial_resync = last_event_id.map(|id| id < current).unwrap_or(false);

    let stream = async_stream(rx, role, needs_initial_resync, current, db);
    Sse::new(stream).keep_alive(KeepAlive::default())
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

fn async_stream(
    rx: crate::events::EventReceiver,
    role: Role,
    emit_initial_resync: bool,
    initial_seq: u64,
    db: Option<std::sync::Arc<crate::db::InstanceDb>>,
) -> impl Stream<Item = Result<Event, Infallible>> {
    futures_util::stream::unfold(
        (
            rx,
            role,
            emit_initial_resync,
            !emit_initial_resync,
            initial_seq,
            db,
        ),
        |(mut rx, role, emit_resync, emit_ready, seq, db)| async move {
            if emit_resync {
                let ev = Event::default()
                    .event("resync")
                    .id(seq.to_string())
                    .data(format!(r#"{{"lastSeq":{seq}}}"#));
                return Some((Ok(ev), (rx, role, false, false, seq, db)));
            }
            if emit_ready {
                let ev = Event::default().event("ready").data(r#"{"type":"ready"}"#);
                return Some((Ok(ev), (rx, role, false, false, seq, db)));
            }
            loop {
                let next = rx.recv().await?;
                if !event_visible_to(&next.event, next.user_id.as_deref(), &role) {
                    continue;
                }
                if matches!(
                    next.event,
                    CoreEvent::ShellOutput { .. } | CoreEvent::ShellExit { .. }
                ) && (!terminal_visible_to(next.user_id.as_deref(), &role)
                    || !remote_shell_enabled(&db))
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
                    .id(next.seq.to_string())
                    .data(data);
                return Some((Ok(ev), (rx, role, false, false, next.seq, db)));
            }
        },
    )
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
