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

/// What a caller's terminal runs as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalKind {
    /// The server's own account, with the shell the caller picks: the
    /// desktop, a server with no users, and an admin.
    Own,
    /// The server's account in the command sandbox, writing only in
    /// `folders` and starting in the first, which is also its home.
    Confined { folders: Vec<std::path::PathBuf> },
    /// `ssh` to the user's own login on the server, which asks for its
    /// password or key; Haruspex keeps neither.
    HostAccount { login: String },
}

/// Who a terminal command is for: the server user, whose terminals they
/// are (None on the desktop or a server with no users), and what theirs run as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalCaller {
    pub user_id: Option<String>,
    pub kind: TerminalKind,
}

impl TerminalCaller {
    /// The desktop's and a server with no users': the server's own account.
    pub fn own() -> Self {
        Self {
            user_id: None,
            kind: TerminalKind::Own,
        }
    }
}

/// Host-supplied bridge for interactive PTY commands (`shell_spawn`, `shell_write`,
/// `shell_resize`, `shell_kill`, `shell_list_shells`, etc.), keeping `haruspex-core`
/// decoupled from Tauri and platform PTY crates.
pub trait ShellPtyBridge: Send + Sync {
    /// Dispatch a `shell_*` PTY command for `caller`. A terminal is its
    /// user's alone. Returns `Ok(None)` if `cmd` is unknown.
    fn dispatch(
        &self,
        cmd: &str,
        args: Value,
        caller: &TerminalCaller,
    ) -> Result<Option<Value>, String>;
}

/// What `role`'s terminal runs as, or why they have none. An admin's, and
/// everyone's on the desktop or a server with no users, is the server's own
/// account; anyone else's is what Settings → Users gives them.
pub fn terminal_caller(
    state: &HttpApiState,
    role: &crate::http_api::Role,
) -> Result<TerminalCaller, String> {
    const NONE: &str =
        "Your account has no shell on this server: an admin can give you one in Settings → Users.";
    let user_id = match role {
        crate::http_api::Role::Guest { .. } => return Err(NONE.into()),
        _ if role.may_use_shell() => {
            return Ok(TerminalCaller {
                user_id: role.user_id().map(str::to_string),
                kind: TerminalKind::Own,
            })
        }
        _ => role.user_id().ok_or(NONE)?,
    };
    let user = state
        .core
        .db
        .get_user(user_id)?
        .ok_or("Your account was removed")?;
    let kind = match user.shell {
        crate::db::ShellAccess::Off => return Err(NONE.into()),
        crate::db::ShellAccess::Sandboxed => {
            let folders = state.core.roots_for(Some(user_id))?.unwrap_or_default();
            if folders.is_empty() {
                return Err("None of your folders is there yet: ask an admin to make it.".into());
            }
            TerminalKind::Confined { folders }
        }
        crate::db::ShellAccess::HostAccount => match user.host_login {
            Some(login) if crate::db::valid_host_login(&login) => {
                TerminalKind::HostAccount { login }
            }
            _ => {
                return Err(
                    "Your shell has no login on the server yet: an admin can set one in Settings → Users."
                        .into(),
                )
            }
        },
    };
    Ok(TerminalCaller {
        user_id: Some(user_id.to_string()),
        kind,
    })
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

/// The tools that run something as the server's own account, outside the
/// Python sandbox: a command, a terminal's keys, and a package's install
/// (its build scripts run on the host). A turn for someone who may not use
/// the shell ([`crate::http_api::Role::may_use_shell`]) doesn't get them.
pub(crate) const COMMAND_TOOLS: &[&str] = &[
    "run_command",
    "shell_input",
    "shell_interrupt",
    "install_package",
];

/// [`COMMAND_TOOLS`], as a turn's denied tools take them.
pub(crate) fn command_tools() -> impl Iterator<Item = String> {
    COMMAND_TOOLS.iter().map(|t| t.to_string())
}

/// What a chat turn for `role` may not use: the command tools, unless they
/// may use the shell.
pub(crate) fn denied_for(role: &crate::http_api::Role) -> std::collections::HashSet<String> {
    if role.may_use_shell() {
        Default::default()
    } else {
        command_tools().collect()
    }
}

/// The Shell agent's commands, as against its terminal's.
const SHELL_TURNS: &[&str] = &["shell_send_turn", "shell_steer_turn", "shell_cancel_turn"];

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
    let forbidden =
        |e: &str| Some((StatusCode::FORBIDDEN, Json(json!({ "error": e }))).into_response());
    let caller = match terminal_caller(state, role) {
        Ok(caller) => caller,
        Err(e) => return forbidden(&e),
    };
    // The Shell agent's turns run its tools as the server's own account.
    if caller.kind != TerminalKind::Own && SHELL_TURNS.contains(&cmd) {
        return forbidden("On this server, the Shell agent is for admins.");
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
            match shell_svc.send_turn(
                req,
                Some(Arc::new(crate::http_api::web_interaction::interaction_for(
                    state, role,
                ))),
            ) {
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
            match pty.dispatch(cmd, args, &caller) {
                Ok(Some(val)) => Some((StatusCode::OK, Json(val)).into_response()),
                Ok(None) => None,
                Err(e) => Some(err_500(state, &e)),
            }
        }
    }
}

#[cfg(test)]
mod command_tool_tests {
    use super::*;
    use crate::http_api::{OwnerScopes, Role};

    /// Someone who may not use the shell can't run a command through a
    /// chat or Code turn either: those run as the server's own account too.
    #[test]
    fn a_user_who_isnt_an_admin_gets_no_command_tools() {
        let mut admin = OwnerScopes::ALL;
        admin.admin = true;
        assert!(
            denied_for(&Role::owner_all()).is_empty(),
            "no users: as before"
        );
        assert!(
            denied_for(&Role::owner_with_scopes(admin).for_user(Some("ann".into()))).is_empty()
        );
        let bob = denied_for(&Role::owner_all().for_user(Some("bob".into())));
        for tool in ["run_command", "install_package", "shell_input"] {
            assert!(bob.contains(tool), "{tool}");
        }
    }
}
