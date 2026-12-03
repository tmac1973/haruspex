//! Shared HTTP RPC response helpers used across `rpc_*` dispatch modules.

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde_json::json;

use crate::http_api::routes::{redacted_error, HttpApiState};

pub(crate) fn bad_args(err: impl std::fmt::Display) -> axum::response::Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": format!("Invalid RPC arguments: {err}") })),
    )
        .into_response()
}

pub(crate) fn ok_json<T: serde::Serialize>(val: T) -> axum::response::Response {
    (StatusCode::OK, Json(json!(val))).into_response()
}

pub(crate) fn err_500(state: &HttpApiState, err: &str) -> axum::response::Response {
    redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, err).into_response()
}
