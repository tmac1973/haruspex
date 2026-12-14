//! Authenticated `/api/v1/media/{kind}/{id}` handler with Guest scope enforcement.

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde_json::json;

use crate::http_api::auth::Role;
use crate::http_api::routes::HttpApiState;

/// Pluggable media blob resolver injected by the host (Desktop or Server)
/// for cached images, audio, video, and artifacts.
pub trait MediaResolver: Send + Sync {
    /// Load `(bytes, content_type)` for `(kind, id)` where `kind` is one of
    /// `"images"`, `"audio"`, `"video"`, `"artifacts"`, `"notebook-files"`,
    /// `"voices"` (a saved voice's clip) or `"staged"` (a file the host made
    /// for a browser to download), from the caches of `user_id` (the
    /// caller; `None` is the desktop's one user).
    fn load_media(&self, user_id: Option<&str>, kind: &str, id: &str) -> Option<(Vec<u8>, String)>;

    /// Return true if a Guest scoped to `conversation_id` is permitted to read
    /// `(kind, id)`. Defaults to `false` (strict fail-closed isolation).
    fn guest_can_access(&self, _conversation_id: &str, _kind: &str, _id: &str) -> bool {
        false
    }
}

/// Default no-op resolver when no media cache directory is configured.
pub struct EmptyMediaResolver;

impl MediaResolver for EmptyMediaResolver {
    fn load_media(&self, _: Option<&str>, _kind: &str, _id: &str) -> Option<(Vec<u8>, String)> {
        None
    }
}

pub async fn get_media(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
    Path((kind, id)): Path<(String, String)>,
) -> impl IntoResponse {
    let role = match state
        .auth
        .authenticate_request_opts(&headers, peer_ip.map(|e| e.0 .0), false)
    {
        Ok(r) => r,
        Err(c) => return (c, Json(json!({ "error": "Unauthorized" }))).into_response(),
    };
    if !matches!(
        kind.as_str(),
        "images" | "audio" | "video" | "artifacts" | "notebook-files" | "voices" | "staged"
    ) || id.is_empty()
        || id.contains('/')
        || id.contains('\\')
        || id.contains("..")
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Invalid media path" })),
        )
            .into_response();
    }
    if let Role::Guest {
        conversation_id, ..
    } = &role
    {
        if !state.media.guest_can_access(conversation_id, &kind, &id) {
            return (StatusCode::FORBIDDEN, Json(json!({ "error": "Forbidden" }))).into_response();
        }
    }
    match state.media.load_media(role.user_id(), &kind, &id) {
        Some((bytes, content_type)) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, content_type),
                (header::CACHE_CONTROL, "private, max-age=300".to_string()),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            ],
            bytes,
        )
            .into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Media not found" })),
        )
            .into_response(),
    }
}
