//! Owner-only HTTP RPC handlers for interactive Shell PTY and Shell AI turns,
//! gated server-side by `SettingsSection::Remote` → `ownerApiAllowShell` (default `false`).

use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::http_api::routes::HttpApiState;
use crate::http_api::rpc_util::{bad_args, err_500, ok_json};
use crate::settings::SettingsSection;
use crate::shell::ShellSendTurnRequest;

/// Host-supplied bridge for interactive PTY commands (`shell_spawn`, `shell_write`,
/// `shell_resize`, `shell_kill`, `shell_list_shells`, etc.), keeping `haruspex-core`
/// decoupled from Tauri and platform PTY crates.
pub trait ShellPtyBridge: Send + Sync {
    /// Dispatch a `shell_*` PTY command for `user_id` (the server user
    /// asking, whose terminal it is; None on the desktop or a server with no
    /// users). Returns `Ok(None)` if `cmd` is unknown.
    fn dispatch(
        &self,
        cmd: &str,
        args: Value,
        user_id: Option<&str>,
    ) -> Result<Option<Value>, String>;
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SteerShellArgs {
    session_id: String,
    message: String,
}

/// Dispatch `shell_*` Owner RPCs. Enforces `ownerApiAllowShell` server-side:
/// when disabled, every shell command returns `403 Forbidden`.
pub fn dispatch(
    state: &HttpApiState,
    role: &crate::http_api::Role,
    cmd: &str,
    args: Value,
) -> Option<axum::response::Response> {
    if !cmd.starts_with("shell_") {
        return None;
    }
    if !role.may_use_shell() {
        return Some(
            (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "The shell on this server is for admins." })),
            )
                .into_response(),
        );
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
            let mut req: ShellSendTurnRequest = match serde_json::from_value(inner) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            req.user_id = role.user_id().map(str::to_string);
            match shell_svc.send_turn(req, Some(Arc::new(state.web_interaction.clone()))) {
                Ok(ack) => Some(ok_json(ack)),
                Err(e) => Some(err_500(state, &e)),
            }
        }
        "shell_steer_turn" => {
            let Some(shell_svc) = state.shell.as_ref() else {
                return Some(err_500(state, "Shell turn service is not configured"));
            };
            let a: SteerShellArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            Some(ok_json(shell_svc.steer_turn(&a.session_id, a.message)))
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
            match pty.dispatch(cmd, args, role.user_id()) {
                Ok(Some(val)) => Some((StatusCode::OK, Json(val)).into_response()),
                Ok(None) => None,
                Err(e) => Some(err_500(state, &e)),
            }
        }
    }
}
