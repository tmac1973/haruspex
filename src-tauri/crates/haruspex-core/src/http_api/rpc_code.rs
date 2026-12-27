//! Owner-only HTTP RPC handlers for Code sessions and Code agent turns.

use crate::http_api::rpc_util::user_db;
use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::Deserialize;
use serde_json::Value;

use crate::code::CodeSendTurnRequest;
use crate::db::types::CodeLocation;
use crate::db::CodeSessionMetaPatch;
use crate::http_api::routes::{redacted_error, HttpApiState};
use crate::http_api::rpc_util::{bad_args, err_500, ok_json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdArgs {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionIdArgs {
    session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnOutcomeArgs {
    session_id: String,
    #[serde(default)]
    turn_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NoticeTakeArgs {
    session_id: String,
    subtask_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NoticeFollowArgs {
    session_id: String,
    turn_id: String,
    following: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubtaskIdArgs {
    subtask_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubtaskIdsArgs {
    subtask_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodeSteerArgs {
    session_id: String,
    #[serde(alias = "content")]
    message: String,
    #[serde(default)]
    images: Option<Vec<String>>,
    /// It was said over the reply: an answer that is being written ends.
    #[serde(default)]
    interrupts: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateSessionArgs {
    root: String,
    #[serde(default)]
    wsl_distro: Option<String>,
    #[serde(default)]
    backend: Option<String>,
    #[serde(default)]
    effort: Option<String>,
    #[serde(default)]
    worktree: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveSessionArgs {
    id: String,
    thread: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    notices_seen_at: Option<i64>,
    #[serde(default)]
    agent_branch: Option<String>,
    /// The version the page's thread is based on (`updated_at`).
    #[serde(default)]
    base: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetRootArgs {
    id: String,
    root: String,
    #[serde(default)]
    wsl_distro: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateMetaArgs {
    id: String,
    patch: CodeSessionMetaPatch,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForkArgs {
    id: String,
    at: usize,
    #[serde(default)]
    mode: Option<String>,
}

/// Core has no git of its own to make a worktree with, and a session in the
/// folder itself isn't what was asked for.
const NO_WORKTREES: &str =
    "A new worktree can't be made from a browser yet. Start this session in the Haruspex window, or without a worktree.";

/// Dispatch Code Owner RPCs. Returns `None` if `cmd` is not a code command.
pub fn dispatch(
    state: &HttpApiState,
    role: &crate::http_api::Role,
    cmd: &str,
    args: Value,
) -> Option<axum::response::Response> {
    let resp = match cmd {
        "code_session_list" => match user_db!(state, role, some).list_code_sessions() {
            Ok(v) => ok_json(v),
            Err(e) => err_500(state, &e),
        },
        "code_session_load" => {
            let a: IdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).load_code_session(&a.id) {
                Ok(v) => {
                    // The page has core's notice turns now (`code::notice`).
                    if let Some(code) = state.code.as_ref() {
                        code.notice_turns_seen(&a.id);
                    }
                    ok_json(v)
                }
                Err(e) => redacted_error(&state.core, StatusCode::NOT_FOUND, &e).into_response(),
            }
        }
        "code_session_create" => {
            let a: CreateSessionArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            if a.worktree == Some(true) {
                return Some(
                    redacted_error(&state.core, StatusCode::BAD_REQUEST, NO_WORKTREES)
                        .into_response(),
                );
            }
            let safe_root = match state.core.folder_for(role.user_id(), &a.root) {
                Ok(p) => p.to_string_lossy().into_owned(),
                Err(msg) => {
                    return Some(
                        redacted_error(&state.core, StatusCode::FORBIDDEN, &msg).into_response(),
                    )
                }
            };
            let loc = CodeLocation {
                wsl_distro: a.wsl_distro,
                root: safe_root,
            };
            match user_db!(state, role, some).create_code_session_at(
                &loc,
                a.backend.as_deref(),
                a.effort.as_deref(),
            ) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "code_session_save" => {
            let a: SaveSessionArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            // A notice turn core saved that this page missed goes back in.
            let thread = match state.code.as_ref() {
                Some(code) => code.thread_to_save(&a.id, &a.thread),
                None => std::borrow::Cow::Borrowed(a.thread.as_str()),
            };
            let saved = match user_db!(state, role, some).save_code_session_from(
                &a.id,
                &thread,
                a.title.as_deref(),
                a.base,
            ) {
                Ok(saved) => saved,
                Err(e) => return Some(err_500(state, &e)),
            };
            if !saved.saved {
                return Some(ok_json(saved));
            }
            if a.notices_seen_at.is_some() || a.agent_branch.is_some() {
                if let Err(e) = user_db!(state, role, some).set_code_session_seen(
                    &a.id,
                    a.notices_seen_at,
                    a.agent_branch.as_deref(),
                ) {
                    return Some(err_500(state, &e));
                }
            }
            ok_json(saved)
        }
        "code_session_set_root" => {
            let a: SetRootArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            let safe_root = match state.core.folder_for(role.user_id(), &a.root) {
                Ok(p) => p.to_string_lossy().into_owned(),
                Err(msg) => {
                    return Some(
                        redacted_error(&state.core, StatusCode::FORBIDDEN, &msg).into_response(),
                    )
                }
            };
            let loc = CodeLocation {
                wsl_distro: a.wsl_distro,
                root: safe_root,
            };
            match user_db!(state, role, some).set_code_session_location(&a.id, &loc) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "code_session_update_meta" => {
            let a: UpdateMetaArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).update_code_session_meta(&a.id, &a.patch) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "code_session_delete" => {
            let a: IdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).delete_code_session(&a.id) {
                Ok(()) => {
                    let core = state.core.clone();
                    tokio::spawn(async move { core.forget_python_sessions(vec![a.id]).await });
                    ok_json(Value::Null)
                }
                Err(e) => err_500(state, &e),
            }
        }
        "code_session_fork" => {
            let a: ForkArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            if a.mode.as_deref() == Some("worktree") {
                return Some(
                    redacted_error(&state.core, StatusCode::BAD_REQUEST, NO_WORKTREES)
                        .into_response(),
                );
            }
            match user_db!(state, role, some).fork_code_session(&a.id, a.at) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "code_send_turn" => {
            let Some(code_svc) = state.code.as_ref() else {
                return Some(err_500(state, "Code turn service is not configured"));
            };
            let inner = args.get("req").cloned().unwrap_or(args);
            let mut req: CodeSendTurnRequest = match serde_json::from_value(inner) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            req.user_id = role.user_id().map(str::to_string);
            match state.core.folder_for(role.user_id(), &req.repo_root) {
                Ok(p) => req.repo_root = p.to_string_lossy().into_owned(),
                Err(msg) => {
                    return Some(
                        redacted_error(&state.core, StatusCode::FORBIDDEN, &msg).into_response(),
                    )
                }
            }
            // Who may run commands, and where (`command_policy`). A Code turn
            // runs none at all while the remote shell is off. Its subtasks
            // inherit this.
            let (mut denied, mut reach) = crate::http_api::rpc_shell::command_policy(state, role);
            if !crate::http_api::rpc_shell::is_remote_shell_allowed(state) {
                denied.extend(crate::http_api::rpc_shell::command_tools());
                reach = crate::agent::CommandReach::Denied;
            }
            match code_svc.send_turn_with_denied_tools(
                req,
                Some(Arc::new(crate::http_api::web_interaction::interaction_for(
                    state, role,
                ))),
                None,
                denied,
                reach,
            ) {
                Ok(ack) => ok_json(ack),
                Err(e) => err_500(state, &e),
            }
        }
        "code_cancel_turn" => {
            let Some(code_svc) = state.code.as_ref() else {
                return Some(err_500(state, "Code turn service is not configured"));
            };
            let a: SessionIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            ok_json(
                code_svc.turn_belongs_to(role.user_id(), &a.session_id)
                    && code_svc.cancel_turn(&a.session_id),
            )
        }
        "code_notice_follow" => {
            let Some(code_svc) = state.code.as_ref() else {
                return Some(err_500(state, "Code turn service is not configured"));
            };
            let a: NoticeFollowArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            // Only the session's owner may follow it: its prompts are theirs.
            if let Err(e) = user_db!(state, role, some).load_code_session(&a.session_id) {
                return Some(
                    redacted_error(&state.core, StatusCode::NOT_FOUND, &e).into_response(),
                );
            }
            code_svc.follow_notice_turn(&a.session_id, &a.turn_id, a.following);
            ok_json(Value::Null)
        }
        "code_turn_outcome" => {
            let Some(code_svc) = state.code.as_ref() else {
                return Some(err_500(state, "Code turn service is not configured"));
            };
            let a: TurnOutcomeArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            ok_json(
                code_svc
                    .turn_belongs_to(role.user_id(), &a.session_id)
                    .then(|| match &a.turn_id {
                        Some(turn_id) => code_svc.outcome_of(&a.session_id, turn_id),
                        None => code_svc.turn_outcome(&a.session_id),
                    })
                    .flatten(),
            )
        }
        "code_turn_live" => {
            let Some(code_svc) = state.code.as_ref() else {
                return Some(err_500(state, "Code turn service is not configured"));
            };
            let a: SessionIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            ok_json(
                code_svc
                    .turn_belongs_to(role.user_id(), &a.session_id)
                    .then(|| code_svc.turn_live(role.user_id(), &a.session_id))
                    .flatten(),
            )
        }
        "code_subtask_notice_take" => {
            let Some(code_svc) = state.code.as_ref() else {
                return Some(err_500(state, "Code turn service is not configured"));
            };
            let a: NoticeTakeArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            ok_json(
                code_svc.turn_belongs_to(role.user_id(), &a.session_id)
                    && code_svc.take_subtask_notice(&a.session_id, &a.subtask_id),
            )
        }
        "code_subtasks_live" => {
            let Some(code_svc) = state.code.as_ref() else {
                return Some(err_500(state, "Code turn service is not configured"));
            };
            let a: SubtaskIdsArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            ok_json(code_svc.live_subtasks_of(role.user_id(), &a.subtask_ids))
        }
        "code_cancel_subtask" => {
            let Some(code_svc) = state.code.as_ref() else {
                return Some(err_500(state, "Code turn service is not configured"));
            };
            let a: SubtaskIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            ok_json(code_svc.cancel_subtask_of(role.user_id(), &a.subtask_id))
        }
        "code_steer_turn" => {
            let Some(code_svc) = state.code.as_ref() else {
                return Some(err_500(state, "Code turn service is not configured"));
            };
            let a: CodeSteerArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            ok_json(
                code_svc.turn_belongs_to(role.user_id(), &a.session_id)
                    && code_svc.steer_turn_with_images(
                        &a.session_id,
                        a.message,
                        &a.images.unwrap_or_default(),
                        a.interrupts.unwrap_or_default(),
                    ),
            )
        }
        _ => return None,
    };
    Some(resp)
}
