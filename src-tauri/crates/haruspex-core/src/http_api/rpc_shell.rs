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

    /// Whether terminal `session_id` is there and is `user_id`'s, for a
    /// Shell agent turn that drives it.
    fn owns(&self, _session_id: u32, _user_id: Option<&str>) -> bool {
        false
    }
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
    state.core.remote_shell_allowed()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionIdArgs {
    session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnRunningArgs {
    session_id: String,
    turn_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SteerShellArgs {
    session_id: String,
    message: String,
    /// It was said over the reply: an answer that is being written ends.
    #[serde(default)]
    interrupts: Option<bool>,
}

pub(crate) use crate::tools::reach::command_tools;

/// What a chat or Code turn for `role` may not use, and where its commands
/// run. An admin's (and everyone's on the desktop or a server with no users)
/// run as the server's own account, as before. A user whose Settings → Users
/// → Shell isn't Off runs `run_command` in the command sandbox, held to
/// their folders, and still gets no terminal tools and no `install_package`
/// (whose build scripts would need the server's Python folder). Anyone else
/// runs no command.
pub(crate) fn command_policy(
    state: &HttpApiState,
    role: &crate::http_api::Role,
) -> (
    std::collections::HashSet<String>,
    crate::agent::CommandReach,
) {
    if role.may_use_shell() {
        return (Default::default(), crate::agent::CommandReach::Own);
    }
    let reach = match role {
        crate::http_api::Role::Guest { .. } => crate::agent::CommandReach::Denied,
        _ => match role.user_id() {
            Some(id) => state.core.command_reach_for(Some(id)),
            None => crate::agent::CommandReach::Denied,
        },
    };
    match reach {
        crate::agent::CommandReach::Confined(folders) => {
            confined_policy(folders.as_ref().clone(), false)
        }
        // A device that may not use the shell runs nothing, whoever it is.
        _ => denied_policy(),
    }
}

pub(crate) use crate::tools::reach::{confined_policy, denied_policy};

/// The Shell agent's commands, as against its terminal's.
const SHELL_TURNS: &[&str] = &[
    "shell_send_turn",
    "shell_steer_turn",
    "shell_cancel_turn",
    "shell_turn_running",
    "shell_turn_outcome",
];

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
    // The Shell agent never types into a terminal that is someone's own
    // login: its commands would run as them.
    if matches!(caller.kind, TerminalKind::HostAccount { .. }) && SHELL_TURNS.contains(&cmd) {
        return forbidden("The Shell agent can't drive a terminal that is your own login.");
    }
    // A turn drives its terminal, named by the session's id: only its own.
    if SHELL_TURNS.contains(&cmd) {
        let id = args
            .get("req")
            .unwrap_or(&args)
            .get("sessionId")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<u32>().ok());
        if let Some(id) = id {
            let theirs = state
                .shell_pty
                .as_ref()
                .is_some_and(|pty| pty.owns(id, caller.user_id.as_deref()));
            if !theirs {
                return forbidden("shell session not found");
            }
        }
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
            // A sandboxed user's turn: its commands, in its terminal or not,
            // stay in their folders, and so does the folder it works in.
            if let TerminalKind::Confined { folders } = &caller.kind {
                if !req.cwd.trim().is_empty() {
                    match state.core.folder_for(role.user_id(), &req.cwd) {
                        Ok(dir) => req.cwd = dir.to_string_lossy().into_owned(),
                        Err(e) => return forbidden(&e),
                    }
                }
                (req.denied_tools, req.command_reach) = confined_policy(folders.clone(), true);
            }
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
            Some(ok_json(shell_svc.steer_turn(
                role.user_id(),
                &a.session_id,
                a.message,
                a.interrupts.unwrap_or_default(),
            )))
        }
        "shell_cancel_turn" => {
            let Some(shell_svc) = state.shell.as_ref() else {
                return Some(err_500(state, "Shell turn service is not configured"));
            };
            let a: SessionIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            Some(ok_json(
                shell_svc.cancel_turn(role.user_id(), &a.session_id),
            ))
        }
        "shell_turn_running" => {
            let Some(shell_svc) = state.shell.as_ref() else {
                return Some(err_500(state, "Shell turn service is not configured"));
            };
            let a: TurnRunningArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            Some(ok_json(shell_svc.turn_running(
                role.user_id(),
                &a.session_id,
                &a.turn_id,
            )))
        }
        "shell_turn_outcome" => {
            let Some(shell_svc) = state.shell.as_ref() else {
                return Some(err_500(state, "Shell turn service is not configured"));
            };
            let a: SessionIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            Some(ok_json(
                shell_svc.turn_outcome(role.user_id(), &a.session_id),
            ))
        }
        _ => {
            let pty = state.shell_pty.as_ref()?;
            let closes = (cmd == "shell_kill")
                .then(|| args.get("sessionId").and_then(Value::as_u64))
                .flatten();
            let page = matches!(cmd, "shell_spawn" | "shell_restart")
                .then(|| args.get("page").and_then(Value::as_str).map(str::to_string))
                .flatten();
            match pty.dispatch(cmd, args, &caller) {
                Ok(Some(val)) => {
                    let started = val.get("sessionId").and_then(Value::as_u64);
                    if let (Some(page), Some(id)) = (page, started) {
                        end_with_page(state, role, &page, id);
                    }
                    // The agent's turn there has no terminal left, and a page
                    // that closed sends nothing else to stop it.
                    if let (Some(id), Some(shell)) = (closes, state.shell.as_ref()) {
                        shell.cancel_turn(role.user_id(), &id.to_string());
                    }
                    Some((StatusCode::OK, Json(val)).into_response())
                }
                Ok(None) => None,
                Err(e) => Some(err_500(state, &e)),
            }
        }
    }
}

/// End terminal `id` of `role`'s, and the agent's turn in it, once `page` is
/// gone (`pages`). One closed by then is not there, which is fine.
fn end_with_page(state: &HttpApiState, role: &crate::http_api::Role, page: &str, id: u64) {
    let (Some(pty), turns) = (state.shell_pty.clone(), state.shell.clone()) else {
        return;
    };
    let user = role.user_id().map(str::to_string);
    let caller = TerminalCaller {
        user_id: user.clone(),
        kind: TerminalKind::Own,
    };
    state.pages.shell(role.user_id(), page, move || {
        let _ = pty.dispatch("shell_kill", json!({ "sessionId": id }), &caller);
        if let Some(turns) = turns {
            turns.cancel_turn(user.as_deref(), &id.to_string());
        }
    });
}

#[cfg(test)]
mod command_tool_tests {
    use super::*;
    use crate::agent::CommandReach;
    use crate::db::{InstanceDb, ShellAccess, UserPatch};
    use crate::http_api::{OwnerScopes, Role};
    use crate::settings::SettingsSection;

    /// A server with Ann (admin) and Bob, his folder under `ws`, and remote
    /// shell access as `allow` says.
    fn server(allow: bool) -> (tempfile::TempDir, HttpApiState, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(InstanceDb::open(&dir.path().join("i.db")).unwrap());
        let ann = db.create_user("ann", "h", true, 0).unwrap().id;
        let bob = db.create_user("bob", "h", false, 0).unwrap().id;
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(ws.join("bob")).unwrap();
        let mut cfg = crate::HaruspexCoreConfig::headless(db, dir.path().join("models"));
        cfg.user_files = crate::scope::UserFilesMode::PerUser {
            prepare: None,
            workspaces: Some(ws),
        };
        let core = Arc::new(crate::HaruspexCore::new(cfg));
        crate::settings::put_section_value(
            &core.db,
            SettingsSection::Remote,
            &json!({ "ownerApiAllowShell": allow }),
        )
        .unwrap();
        let chat = Arc::new(crate::chat::ChatTurnService::new(core.clone()));
        let jobs = Arc::new(crate::jobs::JobRunner::new(core.clone()));
        let state = HttpApiState::new(core, chat, jobs, crate::http_api::AuthConfig::new());
        (dir, state, ann, bob)
    }

    fn set_shell(state: &HttpApiState, id: &str, shell: ShellAccess, login: Option<&str>) {
        let patch = UserPatch {
            shell: Some(shell),
            host_login: login.map(str::to_string),
            ..Default::default()
        };
        state.core.db.update_user(id, &patch).unwrap();
    }

    /// An admin's turns run commands as the server, as before; someone with
    /// no shell runs none; someone with one runs `run_command` in their
    /// folders, without the terminal tools or `install_package`, and only
    /// while the admin allows remote shell access.
    #[test]
    fn a_users_commands_follow_their_shell() {
        let (_dir, state, ann, bob) = server(true);
        // What a job of theirs gets, with no device to go by.
        assert_eq!(state.core.command_reach_for(None), CommandReach::Own);
        assert_eq!(state.core.command_reach_for(Some(&ann)), CommandReach::Own);
        assert_eq!(
            state.core.command_reach_for(Some(&bob)),
            CommandReach::Denied
        );
        assert_eq!(
            state.core.command_reach_for(Some("gone")),
            CommandReach::Denied
        );
        let mut admin = OwnerScopes::ALL;
        admin.admin = true;
        let ann = Role::owner_with_scopes(admin).for_user(Some(ann));
        let bob_role = Role::owner_all().for_user(Some(bob.clone()));
        for own in [Role::owner_all(), ann] {
            let (denied, reach) = command_policy(&state, &own);
            assert!(denied.is_empty());
            assert_eq!(reach, CommandReach::Own);
        }

        let (denied, reach) = command_policy(&state, &bob_role);
        assert!(
            crate::tools::reach::COMMAND_TOOLS
                .iter()
                .all(|t| denied.contains(*t)),
            "shell off"
        );
        assert_eq!(reach, CommandReach::Denied);

        let folders = state.core.roots_for(Some(&bob)).unwrap().unwrap();
        for (shell, login) in [
            (ShellAccess::Sandboxed, None),
            (ShellAccess::HostAccount, Some("bob")),
        ] {
            set_shell(&state, &bob, shell, login);
            let (denied, reach) = command_policy(&state, &bob_role);
            assert!(!denied.contains("run_command"), "{shell:?}");
            for tool in ["install_package", "shell_input", "shell_interrupt"] {
                assert!(denied.contains(tool), "{shell:?} {tool}");
            }
            assert_eq!(reach, CommandReach::Confined(Arc::new(folders.clone())));
            assert_eq!(state.core.command_reach_for(Some(&bob)), reach);
            // A turn no page started (Auto-fix's) gets what bob's own would.
            assert_eq!(
                crate::code::unattended_policy(&state.core, Some(&bob)),
                (denied, reach)
            );
        }
        assert!(crate::code::unattended_policy(&state.core, None)
            .0
            .is_empty());

        let (_dir, state, _ann, bob) = server(false);
        set_shell(&state, &bob, ShellAccess::Sandboxed, None);
        assert_eq!(
            state.core.command_reach_for(Some(&bob)),
            CommandReach::Denied
        );
        let (denied, reach) = command_policy(&state, &Role::owner_all().for_user(Some(bob)));
        assert!(denied.contains("run_command"), "remote shell off");
        assert_eq!(reach, CommandReach::Denied);
    }
}
