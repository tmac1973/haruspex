//! `POST /api/v1/upload/{kind}`: a file from a browser, which has no path on
//! this computer to hand over. The body is the file's bytes; `X-Name` and
//! `X-Mime` (percent-encoded) say what it is. The host decides what each
//! `kind` does with it through an [`UploadResolver`].

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde_json::{json, Value};

use crate::http_api::routes::HttpApiState;

/// The largest upload the route reads: a notebook file's 200 MB, plus room.
pub const MAX_UPLOAD_BYTES: usize = 201 * 1_048_576;

/// What the host does with an upload of each kind.
pub trait UploadResolver: Send + Sync {
    /// Take `bytes` (named `name`, of type `mime`) as `kind` for `user` (the
    /// caller; none for the instance's own user) and give back what the page
    /// needs. `None` when the host has no such kind.
    fn upload(
        &self,
        user: Option<&str>,
        kind: &str,
        name: &str,
        mime: &str,
        bytes: Vec<u8>,
    ) -> Option<Result<Value, String>>;
}

/// The default when the host takes no uploads.
pub struct NoUploads;

impl UploadResolver for NoUploads {
    fn upload(
        &self,
        _: Option<&str>,
        _: &str,
        _: &str,
        _: &str,
        _: Vec<u8>,
    ) -> Option<Result<Value, String>> {
        None
    }
}

fn header_text(headers: &HeaderMap, name: &str) -> String {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| percent_decode(v).ok())
        .unwrap_or_default()
}

/// Undo `encodeURIComponent`.
fn percent_decode(s: &str) -> Result<String, ()> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3).ok_or(())?;
            out.push(u8::from_str_radix(hex, 16).map_err(|_| ())?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| ())
}

fn error(status: StatusCode, msg: impl Into<String>) -> axum::response::Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

pub async fn post_upload(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
    Path(kind): Path<String>,
    body: Bytes,
) -> impl IntoResponse {
    let role = match state
        .auth
        .authenticate_request_opts(&headers, peer_ip.map(|e| e.0 .0), true)
    {
        Ok(r) => r,
        Err(c) => return error(c, "Unauthorized"),
    };
    // Adding to a notebook, like everything else that changes it, needs Drive.
    if !role.can_drive() {
        return error(StatusCode::FORBIDDEN, "Drive scope required");
    }
    let name = header_text(&headers, "x-name");
    if name.trim().is_empty() || name.contains('/') || name.contains('\\') {
        return error(StatusCode::BAD_REQUEST, "The file needs a name.");
    }
    if body.is_empty() {
        return error(StatusCode::BAD_REQUEST, "The file is empty.");
    }
    let mime = header_text(&headers, "x-mime");
    let resolver: Arc<dyn UploadResolver> = state.uploads.clone();
    let bytes = body.to_vec();
    let user = role.user_id().map(str::to_string);
    let result = tokio::task::spawn_blocking(move || {
        resolver.upload(user.as_deref(), &kind, &name, &mime, bytes)
    })
    .await;
    match result {
        Ok(Some(Ok(value))) => (StatusCode::OK, Json(value)).into_response(),
        Ok(Some(Err(msg))) => {
            let msg = state.core.redactor.redact(&msg);
            error(StatusCode::BAD_REQUEST, msg)
        }
        Ok(None) => error(StatusCode::NOT_FOUND, "Unknown upload kind"),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "The upload failed."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_what_encode_uri_component_makes() {
        assert_eq!(
            percent_decode("Big%20Cats%20%E2%80%94%20notes.md").unwrap(),
            "Big Cats — notes.md"
        );
        assert_eq!(percent_decode("plain.txt").unwrap(), "plain.txt");
        assert!(percent_decode("bad%2").is_err());
        assert!(percent_decode("bad%zz").is_err());
    }
}
