//! Owner-only HTTP RPC handlers for interactive Shell PTY and Shell AI turns,
//! gated server-side by `SettingsSection::Remote` → `ownerApiAllowShell` (default `false`).

use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::http_api::routes::{redacted_error, HttpApiState};
use crate::settings::SettingsSection;
use crate::shell::ShellSendTurnRequest;

/// Host-supplied bridge for interactive PTY commands (`shell_spawn`, `shell_write`,
/// `shell_resize`, `shell_kill`, `shell_list_shells`, etc.), keeping `haruspex-core`
/// decoupled from Tauri and platform PTY crates.
pub trait ShellPtyBridge: Send + Sync {
    /// Dispatch a `shell_*` PTY command. Returns `Ok(None)` if `cmd` is unknown.
    fn dispatch(&self, cmd: &str, args: Value) -> Result<Option<Value>, String>;
}

fn bad_args(err: impl std::fmt::Display) -> axum::response::Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": format!("Invalid RPC arguments: {err}") })),
    )
        .into_response()
}

fn ok_json<T: serde::Serialize>(val: T) -> axum::response::Response {
    (StatusCode::OK, Json(json!(val))).into_response()
}

fn err_500(state: &HttpApiState, err: &str) -> axum::response::Response {
    redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, err).into_response()
}

/// Check `app_settings` (`remote.ownerApiAllowShell`), defaulting to `false`.
pub fn is_remote_shell_allowed(state: &HttpApiState) -> bool {
    crate::settings::get_section_value(&state.core.db, SettingsSection::Remote)
        .ok()
        .flatten()
        .and_then(|v| v.get("ownerApiAllowShell").and_then(Value::as_bool))
        .unwrap_or(false)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionIdArgs {
    session_id: String,
}

/// Dispatch `shell_*` Owner RPCs. Enforces `ownerApiAllowShell` server-side:
/// when disabled, every shell command returns `403 Forbidden`.
pub fn dispatch(state: &HttpApiState, cmd: &str, args: Value) -> Option<axum::response::Response> {
    if !cmd.starts_with("shell_") {
        return None;
    }
    if !is_remote_shell_allowed(state) {
        return Some(
            (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "Remote shell access is disabled on this host. Enable it in Settings → Remote control."
                })),
            )
                .into_response(),
        );
    }

    match cmd {
        "shell_send_turn" => {
            let Some(shell_svc) = state.shell.as_ref() else {
                return Some(err_500(state, "Shell turn service is not configured"));
            };
            let inner = args.get("req").cloned().unwrap_or(args);
            let req: ShellSendTurnRequest = match serde_json::from_value(inner) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match shell_svc.send_turn(req, Some(Arc::new(state.web_interaction.clone()))) {
                Ok(ack) => Some(ok_json(ack)),
                Err(e) => Some(err_500(state, &e)),
            }
        }
        "shell_cancel_turn" => {
            let Some(shell_svc) = state.shell.as_ref() else {
                return Some(err_500(state, "Shell turn service is not configured"));
            };
            let a: SessionIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            Some(ok_json(shell_svc.cancel_turn(&a.session_id)))
        }
        _ => {
            let pty = state.shell_pty.as_ref()?;
            match pty.dispatch(cmd, args) {
                Ok(Some(val)) => Some((StatusCode::OK, Json(val)).into_response()),
                Ok(None) => None,
                Err(e) => Some(err_500(state, &e)),
            }
        }
    }
}
