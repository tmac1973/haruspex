//! Guest chat's routes and the checks every guest turn passes (`guests.rs`).

use std::sync::Arc;

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::http_api::auth::Role;
use crate::http_api::guests::{self, CameBy, GuestInteraction, GuestRefusal};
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
pub(crate) fn admit(state: &HttpApiState, by: CameBy) -> Response {
    let guests = state.auth.guests();
    match guests.admit(by) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::InstanceDb;
    use crate::http_api::guests::GUEST_COOKIE;
    use axum::http::HeaderValue;
    use serde_json::Value;

    fn state(secure: bool) -> (tempfile::TempDir, HttpApiState) {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(InstanceDb::open(&dir.path().join("i.db")).unwrap());
        let cfg = crate::HaruspexCoreConfig::headless(db, dir.path().join("models"));
        let core = Arc::new(crate::HaruspexCore::new(cfg));
        let chat = Arc::new(crate::chat::ChatTurnService::new(core.clone()));
        let jobs = Arc::new(crate::jobs::JobRunner::new(core.clone()));
        let auth = crate::http_api::AuthConfig::new();
        auth.add_owner_token("owner-tok");
        let state = HttpApiState::new(core, chat, jobs, auth).with_secure_cookies(secure);
        (dir, state)
    }

    fn set_cookie(resp: &Response) -> String {
        resp.headers()
            .get(header::SET_COOKIE)
            .expect("a Set-Cookie")
            .to_str()
            .unwrap()
            .to_string()
    }

    async fn body(resp: Response) -> Value {
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    /// The headers a browser sends with the cookie `set` gave it.
    fn with(set: &str) -> HeaderMap {
        let pair = set.split(';').next().unwrap();
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, HeaderValue::from_str(pair).unwrap());
        h.insert(
            crate::http_api::auth::CSRF_HEADER,
            HeaderValue::from_static("1"),
        );
        h
    }

    #[tokio::test]
    async fn nobody_is_admitted_while_guest_chat_is_off() {
        let (_dir, state) = state(false);
        let resp = admit(&state, CameBy::Link);
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert!(resp.headers().get(header::SET_COOKIE).is_none());
    }

    #[tokio::test]
    async fn an_admitted_guest_gets_a_cookie_for_its_first_chat() {
        let (_dir, state) = state(false);
        state.auth.guests().set_link(Some("link".into()));
        let resp = admit(&state, CameBy::Link);
        assert_eq!(resp.status(), StatusCode::OK);
        let cookie = set_cookie(&resp);
        assert!(cookie.starts_with(&format!("{GUEST_COOKIE}=")), "{cookie}");
        assert!(cookie.contains("HttpOnly"), "{cookie}");
        assert!(cookie.contains("SameSite=Lax"), "{cookie}");
        assert!(!cookie.contains("Secure"), "{cookie}");
        let role = body(resp).await;
        let conv = role["conversation_id"].as_str().unwrap().to_string();
        assert!(conv.ends_with("-0"), "{conv}");
        // The cookie is a guest's credential for that chat.
        let back = state
            .auth
            .authenticate_request(&with(&cookie), None)
            .unwrap();
        assert!(!back.is_owner());
        assert!(back.can_drive_conversation(&conv));
        assert!(!back.can_read());
    }

    #[tokio::test]
    async fn a_secure_server_marks_the_cookie_secure() {
        let (_dir, state) = state(true);
        state.auth.guests().set_link(Some("link".into()));
        let cookie = set_cookie(&admit(&state, CameBy::Link));
        assert!(cookie.ends_with("; Secure"), "{cookie}");
    }

    #[tokio::test]
    async fn a_new_chat_moves_the_cookie_on() {
        let (_dir, state) = state(false);
        state.auth.guests().set_link(Some("link".into()));
        let first = set_cookie(&admit(&state, CameBy::Link));
        let resp = new_chat(State(state.clone()), None, with(&first)).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let second = set_cookie(&resp);
        assert_ne!(first, second);
        let conv = body(resp).await["conversation_id"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(conv.ends_with("-1"), "{conv}");
        let role = state
            .auth
            .authenticate_request(&with(&second), None)
            .unwrap();
        assert!(role.can_drive_conversation(&conv));
        // The same guest, so an old chat's cookie is still theirs, but it
        // reaches only that chat.
        let old = state
            .auth
            .authenticate_request(&with(&first), None)
            .unwrap();
        assert!(!old.can_drive_conversation(&conv));
    }

    #[tokio::test]
    async fn a_guest_gives_its_name() {
        let (_dir, state) = state(false);
        state.auth.guests().set_link(Some("link".into()));
        let cookie = set_cookie(&admit(&state, CameBy::Link));
        let resp = set_name(
            State(state.clone()),
            None,
            with(&cookie),
            Json(NameBody {
                name: "  Ann  ".into(),
            }),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(body(resp).await["name"], "Ann");
    }

    #[tokio::test]
    async fn only_a_guest_has_a_guest_chat() {
        let (_dir, state) = state(false);
        state.auth.guests().set_link(Some("link".into()));
        let mut owner = HeaderMap::new();
        owner.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer owner-tok"),
        );
        let resp = new_chat(State(state.clone()), None, owner.clone()).await;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let resp = set_name(
            State(state.clone()),
            None,
            owner,
            Json(NameBody { name: "x".into() }),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        // Nobody signed in at all.
        let resp = new_chat(State(state.clone()), None, HeaderMap::new()).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        // A cookie from before the link changed is no credential.
        let cookie = set_cookie(&admit(&state, CameBy::Link));
        state.auth.guests().set_link(Some("another".into()));
        let resp = new_chat(State(state.clone()), None, with(&cookie)).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }
}
