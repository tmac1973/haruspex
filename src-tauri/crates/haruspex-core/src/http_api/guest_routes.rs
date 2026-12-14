//! Guest chat's routes and the checks every guest turn passes (`guests.rs`).

use std::sync::Arc;

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::http_api::auth::Role;
use crate::http_api::guests::{self, GuestInteraction, GuestRefusal};
use crate::http_api::routes::HttpApiState;
use crate::tools::InteractionDelegate;

fn error(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

/// The refusal a guest sees.
pub(crate) fn refusal(r: GuestRefusal) -> Response {
    match r {
        GuestRefusal::Off => error(StatusCode::NOT_FOUND, "Guest chat is off."),
        GuestRefusal::Full => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Too many people are connected. Try again later.",
        ),
    }
}

/// A new guest's role and cookie, or why not.
pub(crate) fn admit(state: &HttpApiState) -> Response {
    let guests = state.auth.guests();
    match guests.admit() {
        Ok((id, chat)) => with_cookie(state, &id, chat),
        Err(r) => refusal(r),
    }
}

fn with_cookie(state: &HttpApiState, guest_id: &str, chat: u32) -> Response {
    let guests = state.auth.guests();
    let Some(cookie) = guests.set_cookie(guest_id, chat, state.secure_cookies) else {
        return refusal(GuestRefusal::Off);
    };
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(json!(guests.role_for(guest_id, chat))),
    )
        .into_response()
}

/// The guest a request comes from: its id and chat number.
fn guest_of(role: &Role) -> Option<(String, u32)> {
    match role {
        Role::Guest {
            guest_id: Some(id),
            conversation_id,
            ..
        } => {
            let chat = conversation_id.rsplit('-').next()?.parse().ok()?;
            Some((id.clone(), chat))
        }
        _ => None,
    }
}

#[allow(clippy::result_large_err)]
fn guest_role(
    state: &HttpApiState,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: &HeaderMap,
) -> Result<(String, u32), Response> {
    let role = state
        .auth
        .authenticate_request(headers, peer_ip.map(|e| e.0 .0))
        .map_err(|c| error(c, "Unauthorized"))?;
    guest_of(&role).ok_or_else(|| error(StatusCode::FORBIDDEN, "Only a guest has a guest chat."))
}

/// `POST /api/v1/guest/new-chat`: the guest's next chat; its cookie moves on.
pub(crate) async fn new_chat(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
) -> Response {
    match guest_role(&state, peer_ip, &headers) {
        Ok((id, chat)) => {
            let next = state.auth.guests().new_chat(&id, chat);
            with_cookie(&state, &id, next)
        }
        Err(r) => r,
    }
}

#[derive(Deserialize)]
pub(crate) struct NameBody {
    name: String,
}

/// `POST /api/v1/guest/name`: the name a guest gives, for its chats' titles
/// and the owner's list.
pub(crate) async fn set_name(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
    Json(body): Json<NameBody>,
) -> Response {
    match guest_role(&state, peer_ip, &headers) {
        Ok((id, chat)) => {
            state.auth.guests().set_name(&id, &body.name);
            (
                StatusCode::OK,
                Json(json!(state.auth.guests().role_for(&id, chat))),
            )
                .into_response()
        }
        Err(r) => r,
    }
}

/// The checks a guest's turn passes before it starts: size, one at a time,
/// the shared rate, and a titled conversation with memory off. Nothing for
/// an owner.
#[allow(clippy::result_large_err)]
pub(crate) fn guest_turn_gate(
    state: &HttpApiState,
    role: &Role,
    conversation_id: &str,
    content: &str,
) -> Result<(), Response> {
    let Some((guest_id, _)) = guest_of(role) else {
        return Ok(());
    };
    if content.len() > guests::MAX_MESSAGE_BYTES {
        return Err(error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "That message is too long.",
        ));
    }
    if state.chat.conversation_busy(conversation_id) {
        return Err(error(
            StatusCode::CONFLICT,
            "Still answering. Wait for it, or stop it first.",
        ));
    }
    let g = state.auth.guests();
    if !g.take_turn() {
        return Err(error(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many messages right now. Try again in a minute.",
        ));
    }
    if state
        .core
        .scopes
        .local()
        .db
        .get_conversation(conversation_id)
        .is_err()
    {
        let who = g.name(&guest_id).unwrap_or_else(|| "Guest".to_string());
        let start: String = content.chars().take(50).collect();
        let title = format!("{who}: {}", start.trim());
        state
            .core
            .scopes
            .local()
            .db
            .create_conversation(conversation_id, &title)
            .map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, &e))?;
    }
    // A guest's chat is never remembered.
    let _ = state
        .core
        .scopes
        .local()
        .db
        .set_memory_enabled(conversation_id, false);
    Ok(())
}

/// The questions and approvals of a turn sent over HTTP: a guest's go
/// through [`GuestInteraction`].
pub(crate) fn turn_delegate(state: &HttpApiState, role: &Role) -> Arc<dyn InteractionDelegate> {
    let delegate = crate::http_api::web_interaction::interaction_for(state, role);
    if role.is_owner() {
        Arc::new(delegate)
    } else {
        Arc::new(GuestInteraction::new(delegate))
    }
}
