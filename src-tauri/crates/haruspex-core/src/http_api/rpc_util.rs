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

/// The scope of `role`'s user (#1782): a server user's own, else the
/// instance's own user's. A guest's chat is the instance's until guest links
/// have owners.
pub(crate) fn scope_for(
    state: &HttpApiState,
    role: &crate::http_api::Role,
) -> Result<crate::scope::UserScope, Box<axum::response::Response>> {
    state
        .core
        .scopes
        .get(role.user_id())
        .map_err(|e| Box::new(err_500(state, &e)))
}

/// The tables of `role`'s user, as [`scope_for`].
pub(crate) fn user_db_for(
    state: &HttpApiState,
    role: &crate::http_api::Role,
) -> Result<crate::db::UserDb, Box<axum::response::Response>> {
    scope_for(state, role).map(|scope| scope.db)
}

/// [`scope_for`], returning its error response from the handler.
macro_rules! user_scope {
    ($state:expr, $role:expr) => {
        match crate::http_api::rpc_util::scope_for(&$state, &$role) {
            Ok(scope) => scope,
            Err(resp) => return *resp,
        }
    };
}
pub(crate) use user_scope;

/// [`user_db_for`], returning its error response from the handler (wrapped
/// in `Some` with `some`, for a dispatcher that returns an `Option`).
macro_rules! user_db {
    ($state:expr, $role:expr) => {
        match crate::http_api::rpc_util::user_db_for(&$state, &$role) {
            Ok(db) => db,
            Err(resp) => return *resp,
        }
    };
    ($state:expr, $role:expr, some) => {
        match crate::http_api::rpc_util::user_db_for(&$state, &$role) {
            Ok(db) => db,
            Err(resp) => return Some(*resp),
        }
    };
}
pub(crate) use user_db;
