//! Typed `POST /api/v1/rpc/{cmd}` dispatcher directly on `HttpApiState`
//! enforcing `Role::Owner` vs `Role::Guest` RBAC per command.

use crate::http_api::rpc_util::{bad_args, user_db};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::chat::ChatSendTurnRequest;
use crate::db::AuditOutcome;
use crate::events::{CoreEvent, EventBus};
use crate::http_api::audit::{audited, target_of, AuditEvent};
use crate::http_api::auth::Role;
use crate::http_api::host_rpc::FolderArg;
use crate::http_api::routes::{redacted_error, HttpApiState};
use crate::services::home::build_home_snapshot;
use crate::settings::SettingsSection;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionIdArgs {
    session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConvIdArgs {
    conversation_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnRunningArgs {
    conversation_id: String,
    turn_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EphemeralCancelArgs {
    request_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatSendArgs {
    conversation_id: String,
    content: String,
    #[serde(default)]
    workdir: Option<String>,
    #[serde(default)]
    thinking_enabled: Option<bool>,
    #[serde(default)]
    reasoning_effort: Option<String>,
    #[serde(default)]
    custom_instructions: Option<String>,
    #[serde(default)]
    images: Option<Vec<String>>,
    #[serde(default)]
    max_iterations: Option<u32>,
    #[serde(default)]
    deep_research: Option<bool>,
    #[serde(default)]
    spoken: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatSteerArgs {
    conversation_id: String,
    #[serde(alias = "message")]
    content: String,
    #[serde(default)]
    images: Option<Vec<String>>,
    /// It was said over the reply: an answer that is being written ends.
    #[serde(default)]
    interrupts: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InteractionReplyArgs {
    #[serde(alias = "requestId")]
    prompt_id: String,
    #[serde(default)]
    session_id: String,
    /// False when there is no answer, and `error` says why.
    #[serde(default = "yes")]
    ok: bool,
    #[serde(default)]
    payload: Value,
    #[serde(default)]
    error: Option<String>,
}

fn yes() -> bool {
    true
}

impl InteractionReplyArgs {
    fn answer(self) -> Result<Value, String> {
        if self.ok {
            return Ok(self.payload);
        }
        Err(self
            .error
            .unwrap_or_else(|| "The question was closed without an answer".into()))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DbIdArgs {
    id: String,
}

#[derive(Deserialize)]
struct AudioHashArgs {
    hash: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DbCreateConvArgs {
    id: String,
    title: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DbSaveMessageArgs {
    conversation_id: String,
    role: String,
    content: String,
    #[serde(default)]
    tool_calls: Option<String>,
    #[serde(default)]
    tool_call_id: Option<String>,
    #[serde(default)]
    steps: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DbReplaceMessagesArgs {
    conversation_id: String,
    messages: Vec<crate::db::MessageInput>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DbTruncateMessagesArgs {
    conversation_id: String,
    keep: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DbUpdateLastMessageStepsArgs {
    conversation_id: String,
    #[serde(default)]
    steps: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DbSetUnreadArgs {
    id: String,
    unread: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DbSetWorkdirArgs {
    id: String,
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DbSearchArgs {
    query: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JobsRunNowArgs {
    job_id: i64,
    #[serde(default)]
    trigger: Option<String>,
}

/// What started a run, as the Jobs tab names it. A client names one of these
/// or the run counts as started by hand.
const JOB_TRIGGERS: &[&str] = &["manual", "scheduled", "chained", "email", "github"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JobsCancelRunArgs {
    run_id: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsSectionArgs {
    section: SettingsSection,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsUpdateArgs {
    section: SettingsSection,
    #[serde(alias = "payload")]
    value: Value,
    /// The page's id, which the event of this change carries.
    #[serde(default)]
    by: Option<String>,
}

/// Say that every section is back to its defaults.
fn publish_reset(events: &EventBus) {
    for &section in SettingsSection::FRONTEND_SECTIONS {
        events.publish(CoreEvent::settings_changed_by_page(section, None));
    }
}

fn forbidden() -> axum::response::Response {
    (StatusCode::FORBIDDEN, Json(json!({ "error": "Forbidden" }))).into_response()
}

fn forbidden_msg(msg: impl Into<String>) -> axum::response::Response {
    (StatusCode::FORBIDDEN, Json(json!({ "error": msg.into() }))).into_response()
}

#[allow(clippy::result_large_err)]
fn require_owner_read(role: &Role) -> Result<(), axum::response::Response> {
    if role.can_read() {
        Ok(())
    } else {
        Err(forbidden())
    }
}

#[allow(clippy::result_large_err)]
fn require_owner_drive(role: &Role) -> Result<(), axum::response::Response> {
    if role.can_drive() {
        Ok(())
    } else {
        Err(forbidden_msg("Drive scope required"))
    }
}

#[allow(clippy::result_large_err)]
fn require_owner_settings(role: &Role) -> Result<(), axum::response::Response> {
    if role.can_write_settings() {
        Ok(())
    } else {
        Err(forbidden_msg("Settings scope required"))
    }
}

/// The answer for a settings write that was refused.
fn settings_error(
    state: &HttpApiState,
    e: crate::settings::RemoteSettingsError,
) -> axum::response::Response {
    match e {
        crate::settings::RemoteSettingsError::Forbidden(msg) => forbidden_msg(msg),
        crate::settings::RemoteSettingsError::BadRequest(msg) => {
            redacted_error(&state.core, StatusCode::BAD_REQUEST, &msg).into_response()
        }
        crate::settings::RemoteSettingsError::Internal(msg) => {
            redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &msg).into_response()
        }
    }
}

#[allow(clippy::result_large_err)]
fn require_admin(role: &Role) -> Result<(), axum::response::Response> {
    if role.is_admin() {
        Ok(())
    } else {
        Err(forbidden_msg("Only an administrator's device may do this"))
    }
}

fn is_read_only_owner_rpc(cmd: &str) -> bool {
    matches!(
        cmd,
        "db_home_cards_list"
            | "db_recent_runs_list"
            | "db_job_runs_list_recent"
            | "db_list_jobs"
            | "db_get_job"
            | "db_list_due_jobs"
            | "db_list_job_runs"
            | "db_get_job_run"
            | "db_email_requests_list"
            | "db_email_requests_open"
            | "db_github_requests_list"
            | "db_github_requests_open"
            | "notebook_list"
            | "notebook_get"
            | "notebook_card_get"
            | "notebook_rows_get"
            | "notebook_card_history"
            | "notebook_card_revision"
            | "notebook_search_keyword"
            | "notebook_search"
            | "notebook_trash_list"
            | "notebook_link_status_get"
            | "notebook_conversation"
            | "code_session_list"
            | "code_session_load"
            | "code_turn_live"
            | "code_turn_outcome"
    )
}

/// The largest arguments an owner may send: a message's pictures travel in
/// them as data URLs (up to 8, each downscaled to 1024 px by the input box).
pub const MAX_OWNER_RPC_BYTES: usize = 32 * 1_048_576;

/// The largest arguments a guest may send: text only.
pub const MAX_GUEST_RPC_BYTES: usize = 64 * 1024;

/// Read the request's JSON arguments, at most `limit` bytes of them, as the
/// `Json` extractor would: 415 without a JSON content type, 413 past the
/// limit, 400 when it doesn't parse.
async fn read_args(
    headers: &HeaderMap,
    body: axum::body::Body,
    limit: usize,
) -> Result<Value, (StatusCode, String)> {
    let is_json = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            v.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        })
        .is_some_and(|m| m == "application/json" || m.ends_with("+json"));
    if !is_json {
        return Err((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Expected request with `Content-Type: application/json`".into(),
        ));
    }
    let bytes = axum::body::to_bytes(body, limit).await.map_err(|_| {
        (
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("The request is larger than {limit} bytes."),
        )
    })?;
    serde_json::from_slice(&bytes)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("Invalid JSON: {e}")))
}

/// An administrator's commands that only read, which the settings pages ask
/// for as they open or every few seconds (Settings → Guest chat polls its
/// status and guests): logged at debug, so the log keeps what changed.
const ADMIN_READS: &[&str] = &[
    "owner_api_status",
    "owner_clients_list",
    "owner_trusted_hosts",
    "users_list",
    "users_shell_options",
    "deployed_apps",
    "audit_log_list",
    "remote_status",
    "remote_lan_address",
    "remote_link_qr",
    "remote_trusted_hosts",
    "remote_sessions",
    "camera_watch_status",
    "camera_events_list",
];

/// Dispatch `POST /api/v1/rpc/{cmd}` with strict Owner/Guest RBAC enforcement.
///
/// The caller is authenticated before the body is read, so only an owner's
/// request may be large ([`MAX_OWNER_RPC_BYTES`]); the server's own body
/// limit doesn't apply here.
pub async fn handle_rpc(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
    Path(cmd): Path<String>,
    body: axum::body::Body,
) -> impl IntoResponse {
    let role = match state
        .auth
        .authenticate_request(&headers, peer_ip.map(|e| e.0 .0))
    {
        Ok(r) => r,
        Err(c) => return (c, Json(json!({ "error": "Unauthorized" }))).into_response(),
    };
    let limit = match role {
        Role::Owner { .. } => MAX_OWNER_RPC_BYTES,
        Role::Guest { .. } => MAX_GUEST_RPC_BYTES,
    };
    let args = match read_args(&headers, body, limit).await {
        Ok(v) => v,
        Err((code, error)) => return (code, Json(json!({ "error": error }))).into_response(),
    };
    // Which device asked for what: the log is how an owner sees who changed
    // something (#1782).
    if let Some(device) = role.device_id() {
        log::debug!("[api] device {device}: {cmd}");
    }
    // The audit log (`audit.rs`): the commands that change state or matter
    // for security, and an administrator's refused to someone who isn't one.
    let admin_only = state.host_rpc.access(&cmd) == Some(crate::http_api::HostRpcAccess::Admin);
    let target = (audited(&cmd) || admin_only).then(|| target_of(&cmd, &args));
    let ip = peer_ip.map(|e| e.0 .0);
    let response = dispatch(state.clone(), &role, &cmd, args).await;
    if let Some(target) = target {
        let outcome = AuditOutcome::of_status(response.status().as_u16());
        if audited(&cmd) || outcome == AuditOutcome::Refused {
            state
                .auth
                .audit(AuditEvent::new(Some(&role), ip, &cmd, outcome).with_target(target));
        }
    }
    response
}

/// Run `cmd` for `role`, who is signed in, with its arguments read.
async fn dispatch(
    state: HttpApiState,
    role: &Role,
    cmd: &str,
    args: Value,
) -> axum::response::Response {
    let role = role.clone();
    let cmd = cmd.to_string();
    match cmd.as_str() {
        // --- Guest-accessible (scoped strictly to the Guest's conversation_id) ---
        "chat_send_turn" => {
            // Generated TS RPC wraps the request under `{ req: { ... } }` to match
            // the Tauri command signature, while direct HTTP/script callers may pass
            // flat `{ conversationId, content, ... }`. Accept both.
            let inner = args.get("req").cloned().unwrap_or(args);
            let parsed: ChatSendArgs = match serde_json::from_value(inner) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            if !role.can_drive_conversation(&parsed.conversation_id) {
                return forbidden();
            }
            if let Err(resp) = crate::http_api::guest_routes::guest_turn_gate(
                &state,
                &role,
                &parsed.conversation_id,
                &parsed.content,
            ) {
                return resp;
            }
            let validated_workdir = if role.is_owner() {
                match parsed.workdir.as_deref() {
                    Some(raw) if !raw.trim().is_empty() => {
                        match state.core.folder_for(role.user_id(), raw) {
                            Ok(canon) => Some(canon.to_string_lossy().into_owned()),
                            Err(msg) => return forbidden_msg(msg),
                        }
                    }
                    _ => None,
                }
            } else {
                None
            };
            let (denied_tools, command_reach) =
                crate::http_api::rpc_shell::command_policy(&state, &role);
            let req = ChatSendTurnRequest {
                user_id: role.user_id().map(str::to_string),
                denied_tools,
                command_reach,
                conversation_id: parsed.conversation_id,
                content: parsed.content,
                workdir: validated_workdir,
                thinking_enabled: parsed.thinking_enabled,
                reasoning_effort: parsed.reasoning_effort,
                custom_instructions: if role.is_owner() {
                    parsed.custom_instructions
                } else {
                    None
                },
                images: parsed.images,
                max_iterations: if role.is_owner() {
                    parsed.max_iterations
                } else {
                    None
                },
                deep_research: if role.is_owner() {
                    parsed.deep_research
                } else {
                    None
                },
                spoken: if role.is_owner() { parsed.spoken } else { None },
            };
            let allowlist = role.guest_allowed_tools().map(|s| s.to_vec());
            match state.chat.send_turn_with_allowlist(
                req,
                Some(crate::http_api::guest_routes::turn_delegate(&state, &role)),
                None,
                allowlist,
            ) {
                Ok(ack) => (StatusCode::OK, Json(json!(ack))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "chat_cancel_turn" => {
            let parsed: ConvIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            if !role.can_drive_conversation(&parsed.conversation_id) {
                return forbidden();
            }
            let cancelled = state
                .chat
                .turn_belongs_to(role.user_id(), &parsed.conversation_id)
                && state.chat.cancel_turn(&parsed.conversation_id);
            (StatusCode::OK, Json(json!(cancelled))).into_response()
        }
        "chat_turn_running" => {
            let parsed: TurnRunningArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            if !role.can_drive_conversation(&parsed.conversation_id) {
                return forbidden();
            }
            let running = state
                .chat
                .turn_belongs_to(role.user_id(), &parsed.conversation_id)
                && state
                    .chat
                    .turn_running(&parsed.conversation_id, &parsed.turn_id);
            (StatusCode::OK, Json(json!(running))).into_response()
        }
        // For a page that comes to a turn that already runs: which ones do,
        // and what one has done so far. Not a guest's, whose stream is cut
        // down to what a guest may see.
        "chat_turns_active" => {
            if let Err(resp) = require_owner_read(&role) {
                return resp;
            }
            let turns = state.chat.turns_active(role.user_id());
            (StatusCode::OK, Json(json!(turns))).into_response()
        }
        "chat_turn_live" => {
            if let Err(resp) = require_owner_read(&role) {
                return resp;
            }
            let parsed: ConvIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            let live = state
                .chat
                .turn_live(role.user_id(), &parsed.conversation_id);
            (StatusCode::OK, Json(json!(live))).into_response()
        }
        "chat_steer_turn" => {
            let parsed: ChatSteerArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            if !role.can_drive_conversation(&parsed.conversation_id) {
                return forbidden();
            }
            let steered = state
                .chat
                .turn_belongs_to(role.user_id(), &parsed.conversation_id)
                && state.chat.steer_turn_with_images(
                    &parsed.conversation_id,
                    parsed.content,
                    &parsed.images.unwrap_or_default(),
                    parsed.interrupts.unwrap_or_default(),
                );
            (StatusCode::OK, Json(json!(steered))).into_response()
        }
        // The credit a song's model asks to show where it plays, the score
        // it wrote and the job it came from: a Guest may read them for the songs of its own
        // chat, as `/media/audio`.
        "audio_credit" | "audio_score" | "audio_job" => {
            let parsed: AudioHashArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            if let Role::Guest {
                conversation_id, ..
            } = &role
            {
                if !state
                    .media
                    .guest_can_access(conversation_id, "audio", &parsed.hash)
                {
                    return forbidden();
                }
            } else if let Err(resp) = require_owner_read(&role) {
                return resp;
            }
            let db = user_db!(state, role);
            let read = match cmd.as_str() {
                "audio_score" => db.audio_score(&parsed.hash).map(|s| json!(s)),
                "audio_job" => db.audio_job(&parsed.hash).map(|j| json!(j)),
                _ => db.audio_credit(&parsed.hash).map(|c| json!(c)),
            };
            match read {
                Ok(found) => (StatusCode::OK, Json(found)).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "db_get_conversation" => {
            let parsed: DbIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            if !role.can_access_conversation(&parsed.id) {
                return forbidden();
            }
            match user_db!(state, role).get_conversation(&parsed.id) {
                Ok(conv) => (StatusCode::OK, Json(json!(conv))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::NOT_FOUND, &e).into_response(),
            }
        }
        "core_interaction_reply" => {
            let parsed: InteractionReplyArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            let _ = &parsed.session_id;
            let prompt_id = parsed.prompt_id.clone();
            match state
                .web_interaction
                .resolve_for_role(&prompt_id, &role, parsed.answer())
            {
                Ok(ok) => (StatusCode::OK, Json(json!(ok))).into_response(),
                Err(StatusCode::FORBIDDEN) => forbidden(),
                Err(code) => (code, Json(json!({ "error": "Forbidden" }))).into_response(),
            }
        }

        // --- Owner-only RPC commands ---
        "core_ephemeral_turn" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let inner = args.get("req").cloned().unwrap_or(args);
            let parsed: crate::chat::CoreEphemeralTurnRequest = match serde_json::from_value(inner)
            {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match state.chat.run_ephemeral(parsed).await {
                Ok(res) => (StatusCode::OK, Json(json!(res))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "core_ephemeral_cancel" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let parsed: EphemeralCancelArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            let cancelled = state.chat.cancel_ephemeral(&parsed.request_id);
            (StatusCode::OK, Json(json!(cancelled))).into_response()
        }
        "home_snapshot" => {
            if let Err(resp) = require_owner_read(&role) {
                return resp;
            }
            match build_home_snapshot(&user_db!(state, role)) {
                Ok(snap) => (StatusCode::OK, Json(json!(snap))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "db_list_conversations" => {
            if let Err(resp) = require_owner_read(&role) {
                return resp;
            }
            match user_db!(state, role).list_conversations() {
                Ok(list) => (StatusCode::OK, Json(json!(list))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        // Settings → API keys' "Used by": the jobs and Code sessions naming
        // each key. Ids only, never a key's value.
        "api_key_references" => {
            if let Err(resp) = require_owner_read(&role) {
                return resp;
            }
            // An admin sees what every user names, since a key is the
            // instance's; anyone else their own.
            let users = if role.is_admin() || role.user_id().is_none() {
                state.core.scopes.all().into_iter().map(|s| s.db).collect()
            } else {
                vec![user_db!(state, role)]
            };
            match crate::db::api_key_references_of(&users) {
                Ok(list) => (StatusCode::OK, Json(json!(list))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "db_create_conversation" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let parsed: DbCreateConvArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match user_db!(state, role).create_conversation(&parsed.id, &parsed.title) {
                Ok(()) => (StatusCode::OK, Json(json!(null))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "db_delete_conversation" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let parsed: DbIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match user_db!(state, role).delete_conversation(&parsed.id) {
                Ok(()) => {
                    let core = state.core.clone();
                    tokio::spawn(async move { core.forget_python_sessions(vec![parsed.id]).await });
                    (StatusCode::OK, Json(json!(null))).into_response()
                }
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "db_search_conversations" => {
            if let Err(resp) = require_owner_read(&role) {
                return resp;
            }
            let parsed: DbSearchArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match user_db!(state, role).search_conversations(&parsed.query) {
                Ok(list) => (StatusCode::OK, Json(json!(list))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "db_save_message" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let parsed: DbSaveMessageArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match user_db!(state, role).save_message(
                &parsed.conversation_id,
                &parsed.role,
                &parsed.content,
                parsed.tool_calls.as_deref(),
                parsed.tool_call_id.as_deref(),
                parsed.steps.as_deref(),
            ) {
                Ok(id) => (StatusCode::OK, Json(json!(id))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "db_rename_conversation" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let parsed: DbCreateConvArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match user_db!(state, role).rename_conversation(&parsed.id, &parsed.title) {
                Ok(()) => (StatusCode::OK, Json(json!(null))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "db_replace_messages" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let parsed: DbReplaceMessagesArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match user_db!(state, role).replace_messages(&parsed.conversation_id, &parsed.messages)
            {
                Ok(()) => (StatusCode::OK, Json(json!(null))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "db_truncate_messages" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let parsed: DbTruncateMessagesArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match user_db!(state, role).truncate_messages(&parsed.conversation_id, parsed.keep) {
                Ok(()) => (StatusCode::OK, Json(json!(null))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "db_update_last_message_steps" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let parsed: DbUpdateLastMessageStepsArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match user_db!(state, role)
                .update_last_message_steps(&parsed.conversation_id, parsed.steps.as_deref())
            {
                Ok(()) => (StatusCode::OK, Json(json!(null))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "db_clear_all_conversations" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let db = user_db!(state, role);
            let ids = conversation_ids(&db);
            match db.clear_all_conversations() {
                Ok(()) => {
                    let core = state.core.clone();
                    tokio::spawn(async move { core.forget_python_sessions(ids).await });
                    (StatusCode::OK, Json(json!(null))).into_response()
                }
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        // The window's names (`src/lib/stores/db.ts`) and the API's.
        "db_set_conversation_unread" | "conversation_set_unread" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let parsed: DbSetUnreadArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match user_db!(state, role).set_conversation_unread(&parsed.id, parsed.unread) {
                Ok(()) => (StatusCode::OK, Json(json!(null))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "db_set_conversation_working_dir" | "conversation_set_working_dir" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let parsed: DbSetWorkdirArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            let safe_path = if parsed.path.trim().is_empty() {
                String::new()
            } else {
                match state.core.folder_for(role.user_id(), &parsed.path) {
                    Ok(canon) => canon.to_string_lossy().into_owned(),
                    Err(msg) => return forbidden_msg(msg),
                }
            };
            match user_db!(state, role).set_conversation_working_dir(&parsed.id, &safe_path) {
                Ok(()) => (StatusCode::OK, Json(json!(null))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "chat_compact" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let parsed: ConvIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match state
                .chat
                .compact_conversation(&parsed.conversation_id, role.user_id())
                .await
            {
                Ok(summary) => (StatusCode::OK, Json(json!(summary))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "jobs_run_now" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let parsed: JobsRunNowArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            let trigger = parsed
                .trigger
                .as_deref()
                .filter(|t| JOB_TRIGGERS.contains(t))
                .unwrap_or("manual");
            let scope = crate::http_api::rpc_util::user_scope!(state, role);
            match state.jobs.run_now(&scope, parsed.job_id, trigger) {
                Ok(run_id) => (StatusCode::OK, Json(json!(run_id))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::BAD_REQUEST, &e).into_response(),
            }
        }
        "jobs_cancel_run" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let parsed: JobsCancelRunArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            let ok = state.jobs.cancel_run(role.user_id(), parsed.run_id);
            (StatusCode::OK, Json(json!(ok))).into_response()
        }
        "jobs_active_runs" | "jobs_list_active" => {
            if let Err(resp) = require_owner_read(&role) {
                return resp;
            }
            (
                StatusCode::OK,
                Json(json!(state.jobs.list_active(role.user_id()))),
            )
                .into_response()
        }
        "settings_get_all" | "settings_load_all" => {
            // Read, as `GET /api/v1/settings` explains.
            if let Err(resp) = require_owner_read(&role) {
                return resp;
            }
            let user = user_db!(state, role);
            match crate::settings::personal::load_all_frontend_for(&state.core.db, &user) {
                Ok(mut snap) => {
                    // Only the MCP servers theirs to use.
                    crate::tools::mcp::access::show_servers_in_snapshot(
                        &state.core.db,
                        role.user_id(),
                        &user,
                        &mut snap,
                    );
                    let mut val = serde_json::to_value(&snap).unwrap_or_else(|_| json!({}));
                    crate::settings::redact_for_remote(&mut val, &state.core.redactor);
                    (StatusCode::OK, Json(val)).into_response()
                }
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "generation_spend_get" => {
            if let Err(resp) = require_owner_read(&role) {
                return resp;
            }
            let db = state.core.db.clone();
            (
                StatusCode::OK,
                Json(json!(crate::generation_spend::spend(&db))),
            )
                .into_response()
        }
        "generation_spend_record" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let parsed: crate::generation_spend::GenerationSpendRecordArgs =
                match serde_json::from_value(args) {
                    Ok(v) => v,
                    Err(e) => return bad_args(e),
                };
            let spend = crate::generation_spend::record(
                &state.core.db,
                parsed.what,
                parsed.made,
                parsed.usd,
            );
            (StatusCode::OK, Json(json!(spend))).into_response()
        }
        "generation_spend_adopt" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let parsed: crate::generation_spend::GenerationSpendAdoptArgs =
                match serde_json::from_value(args) {
                    Ok(v) => v,
                    Err(e) => return bad_args(e),
                };
            let spend = crate::generation_spend::adopt(&state.core.db, &parsed.spend);
            (StatusCode::OK, Json(json!(spend))).into_response()
        }
        "generation_spend_reset" => {
            if let Err(resp) = require_owner_settings(&role) {
                return resp;
            }
            let spend = crate::generation_spend::reset(&state.core.db);
            (StatusCode::OK, Json(json!(spend))).into_response()
        }
        "settings_reset_defaults" => {
            // A user with their own file resets their own personal
            // settings; the instance's take Settings. A guest has neither.
            if !role.is_owner() {
                return forbidden();
            }
            let scope = crate::http_api::rpc_util::user_scope!(state, role);
            let user = scope.db.clone();
            let own = !user.same_file_as(&state.core.db);
            if own {
                // Their own MCP servers aren't settings to reset: they stay,
                // with their tokens.
                let servers = crate::tools::mcp::access::own_servers_json(&state.core.db, &user);
                let reset = crate::settings::personal::reset_personal(&user).and_then(|()| {
                    if servers.is_empty() {
                        Ok(())
                    } else {
                        crate::tools::mcp::access::put_own_servers(&state.core.db, &user, servers)
                    }
                });
                if let Err(e) = reset {
                    return redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                        .into_response();
                }
                if !role.can_write_settings() {
                    publish_reset(&scope.events);
                    return (StatusCode::OK, Json(json!(null))).into_response();
                }
            }
            if let Err(resp) = require_owner_settings(&role) {
                return resp;
            }
            match crate::settings::reset_frontend_defaults_remote(&state.core.db) {
                Ok(()) => {
                    publish_reset(&state.core.events);
                    (StatusCode::OK, Json(json!(null))).into_response()
                }
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "core_run_python" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            if !crate::http_api::rpc_shell::is_remote_shell_allowed(&state) {
                return forbidden_msg(
                    "Remote code execution is disabled on this host. Enable remote shell access in Settings → Remote control.",
                );
            }
            let mut req: crate::tools::native::python::PythonExecutionRequest =
                match serde_json::from_value(args) {
                    Ok(v) => v,
                    Err(e) => return bad_args(e),
                };
            if let Some(raw_wd) = req.workdir.as_deref() {
                if !raw_wd.trim().is_empty() {
                    match state.core.folder_for(role.user_id(), raw_wd) {
                        Ok(canon) => req.workdir = Some(canon.to_string_lossy().into_owned()),
                        Err(msg) => return forbidden_msg(msg),
                    }
                }
            }
            match state.core.run_python(req).await {
                Ok(res) => (StatusCode::OK, Json(json!(res))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "core_reset_python" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            if !crate::http_api::rpc_shell::is_remote_shell_allowed(&state) {
                return forbidden_msg(
                    "Remote code execution is disabled on this host. Enable remote shell access in Settings → Remote control.",
                );
            }
            let parsed: SessionIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match state.core.python.reset_session(&parsed.session_id).await {
                Ok(()) => (StatusCode::OK, Json(json!(null))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "settings_get_section" => {
            if let Err(resp) = require_owner_read(&role) {
                return resp;
            }
            let parsed: SettingsSectionArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            if !parsed.section.is_frontend() {
                return forbidden();
            }
            let user = user_db!(state, role);
            match crate::settings::personal::get_section_value_for(
                &state.core.db,
                &user,
                parsed.section,
            ) {
                Ok(mut val) => {
                    if let Some(ref mut inner) = val {
                        crate::settings::redact_for_remote(inner, &state.core.redactor);
                        if parsed.section == SettingsSection::Integrations {
                            crate::tools::mcp::access::show_servers_for(
                                &state.core.db,
                                role.user_id(),
                                &user,
                                inner,
                            );
                        }
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "section": parsed.section, "value": val })),
                    )
                        .into_response()
                }
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "settings_update_section" => {
            let parsed: SettingsUpdateArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            let scope = crate::http_api::rpc_util::user_scope!(state, role);
            // On a server where each user has their own file, their personal
            // settings go there: anyone signed in may change their own.
            let own = !scope.db.same_file_as(&state.core.db);
            if own && !role.can_write_settings() {
                if !role.is_owner() {
                    return forbidden();
                }
                return match crate::settings::personal::put_personal_keys(
                    &state.core.db,
                    &scope.db,
                    parsed.section,
                    &parsed.value,
                ) {
                    Ok(()) => {
                        scope.events.publish(CoreEvent::settings_changed_by_page(
                            parsed.section,
                            parsed.by,
                        ));
                        (StatusCode::OK, Json(json!(null))).into_response()
                    }
                    Err(e) => settings_error(&state, e),
                };
            }
            if let Err(resp) = require_owner_settings(&role) {
                return resp;
            }
            // An administrator's browser stands in for the window, so the
            // settings that stay on the computer are its to change too.
            let saved = if role.is_admin() && own {
                crate::settings::personal::put_section_value_split(
                    &state.core.db,
                    &scope.db,
                    parsed.section,
                    &parsed.value,
                )
            } else if role.is_admin() {
                crate::settings::put_section_value_admin(
                    &state.core.db,
                    parsed.section,
                    &parsed.value,
                )
            } else {
                crate::settings::put_section_value_remote(
                    &state.core.db,
                    parsed.section,
                    &parsed.value,
                )
            };
            match saved {
                Ok(()) => {
                    log::info!(
                        "[api] device {}: changed settings section {}",
                        role.device_id().unwrap_or("(none)"),
                        parsed.section.as_str()
                    );
                    state
                        .core
                        .events
                        .publish(CoreEvent::settings_changed_by_page(
                            parsed.section,
                            parsed.by,
                        ));
                    (StatusCode::OK, Json(json!(null))).into_response()
                }
                Err(e) => settings_error(&state, e),
            }
        }
        // A browser has no folder dialog: its picker walks the host's folders
        // through this. Names only, and only for an owner's device that may drive.
        "host_folder_list" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let parsed: crate::services::HostFolderListArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            let roots = match state.core.roots_for(role.user_id()) {
                Ok(roots) => roots,
                Err(e) => return forbidden_msg(e),
            };
            let own = match state.core.own_folder(role.user_id()) {
                Ok(own) => own,
                Err(e) => return forbidden_msg(e),
            };
            match crate::services::list_host_folders_within(
                &parsed,
                roots.as_deref(),
                own.as_deref(),
            ) {
                Ok(listing) => (StatusCode::OK, Json(json!(listing))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::BAD_REQUEST, &e).into_response(),
            }
        }
        // The same picker's New folder: only inside the folders it may list.
        "host_folder_create" => {
            if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            let parsed: crate::services::HostFolderCreateArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            let roots = match state.core.roots_for(role.user_id()) {
                Ok(roots) => roots,
                Err(e) => return forbidden_msg(e),
            };
            match crate::services::create_host_folder_within(&parsed, roots.as_deref()) {
                Ok(path) => (StatusCode::OK, Json(json!(path))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::BAD_REQUEST, &e).into_response(),
            }
        }
        _ => {
            if let Some(access) = state.host_rpc.access(cmd.as_str()) {
                let allowed = match access {
                    crate::http_api::HostRpcAccess::Read => require_owner_read(&role),
                    crate::http_api::HostRpcAccess::Drive => require_owner_drive(&role),
                    crate::http_api::HostRpcAccess::Admin => require_admin(&role),
                };
                let device = role.device_id().unwrap_or("(none)");
                if let Err(resp) = allowed {
                    if access == crate::http_api::HostRpcAccess::Admin {
                        log::warn!("[api] device {device}: refused {cmd}, not an administrator");
                    }
                    return resp;
                }
                if access == crate::http_api::HostRpcAccess::Admin {
                    if ADMIN_READS.contains(&cmd.as_str()) {
                        log::debug!("[api] device {device}: {cmd}");
                    } else {
                        log::info!("[api] device {device}: {cmd}");
                    }
                }
                let folder = match state.host_rpc.folder_arg(cmd.as_str()) {
                    None => None,
                    Some(arg) => {
                        let text = |field: &str| args.get(field).and_then(Value::as_str);
                        let (field, name) = match arg {
                            FolderArg::At(field) => (field, None),
                            FolderArg::NewIn { parent, name } => (parent, text(name)),
                        };
                        let named = text(field).unwrap_or("");
                        let checked = match name {
                            Some(name) => state.core.parent_for(role.user_id(), named, name),
                            None => state.core.folder_for(role.user_id(), named),
                        };
                        match checked {
                            Ok(folder) => Some(folder),
                            Err(e) => return forbidden_msg(state.core.redactor.redact(&e)),
                        }
                    }
                };
                let caller = crate::http_api::HostRpcCaller {
                    user_id: role.user_id().map(str::to_string),
                    admin: role.is_admin(),
                    folder,
                };
                return match state.host_rpc.call(cmd.as_str(), args, caller).await {
                    Ok(value) => (StatusCode::OK, Json(value)).into_response(),
                    Err(e) => {
                        redacted_error(&state.core, StatusCode::BAD_REQUEST, &e).into_response()
                    }
                };
            }
            if is_read_only_owner_rpc(cmd.as_str()) {
                if let Err(resp) = require_owner_read(&role) {
                    return resp;
                }
            } else if let Err(resp) = require_owner_drive(&role) {
                return resp;
            }
            if let Some(resp) =
                crate::http_api::rpc_jobs::dispatch(&state, &role, cmd.as_str(), args.clone())
            {
                return resp;
            }
            if let Some(resp) =
                crate::http_api::rpc_notebooks::dispatch(&state, &role, cmd.as_str(), args.clone())
                    .await
            {
                return resp;
            }
            if let Some(resp) =
                crate::http_api::rpc_code::dispatch(&state, &role, cmd.as_str(), args.clone())
            {
                return resp;
            }
            if let Some(resp) =
                crate::http_api::rpc_shell::dispatch(&state, &role, cmd.as_str(), args)
            {
                return resp;
            }
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": format!("Unknown RPC command: {cmd}") })),
            )
                .into_response()
        }
    }
}

/// Every chat's id, for what goes with them when they're all cleared.
fn conversation_ids(db: &crate::db::UserDb) -> Vec<String> {
    db.list_conversations()
        .unwrap_or_default()
        .into_iter()
        .map(|c| c.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::InstanceDb;
    use crate::http_api::auth::OwnerScopes;
    use crate::http_api::host_rpc::{HostRpc, HostRpcAccess, HostRpcCaller, HostRpcFuture};
    use std::sync::Arc;

    /// A host with one command at each access level, which always succeeds.
    struct LevelledHost;

    impl HostRpc for LevelledHost {
        fn access(&self, cmd: &str) -> Option<HostRpcAccess> {
            match cmd {
                "test_host_read" => Some(HostRpcAccess::Read),
                "test_host_drive" => Some(HostRpcAccess::Drive),
                "test_host_admin" => Some(HostRpcAccess::Admin),
                _ => None,
            }
        }

        fn folder_arg(&self, _: &str) -> Option<FolderArg> {
            None
        }

        fn call(&self, _: &str, _: Value, _: HostRpcCaller) -> HostRpcFuture {
            Box::pin(async { Ok(json!(true)) })
        }
    }

    /// A question closed in a browser stops its turn, as in the window: the
    /// turn must not read it as an answer.
    #[tokio::test]
    async fn a_question_closed_in_a_browser_is_no_answer() {
        let (_dir, state) = state();
        let mut events = state.core.events.subscribe();
        let asker = state.web_interaction.clone();
        let asking = tokio::spawn(async move {
            let question = crate::tools::UserQuestionRequest {
                session_id: "s1".into(),
                ..Default::default()
            };
            crate::tools::InteractionDelegate::ask_user(&asker, question, Default::default()).await
        });
        let asked = events.recv().await.expect("the prompt is published").event;
        let crate::events::CoreEvent::PromptRequest { prompt_id, .. } = asked else {
            panic!("expected the prompt, got {asked:?}");
        };
        let args =
            json!({ "requestId": prompt_id, "ok": false, "payload": null, "error": "Aborted" });
        let role = owner(true, true, false, false);
        let res = dispatch(state.clone(), &role, "core_interaction_reply", args).await;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(asking.await.unwrap(), Err("Aborted".to_string()));
    }

    fn state() -> (tempfile::TempDir, HttpApiState) {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(InstanceDb::open(&dir.path().join("i.db")).unwrap());
        let cfg = crate::HaruspexCoreConfig::headless(db, dir.path().join("models"));
        let core = Arc::new(crate::HaruspexCore::new(cfg));
        let chat = Arc::new(crate::chat::ChatTurnService::new(core.clone()));
        let jobs = Arc::new(crate::jobs::JobRunner::new(core.clone()));
        let state = HttpApiState::new(core, chat, jobs, crate::http_api::AuthConfig::new())
            .with_host_rpc(Arc::new(LevelledHost));
        (dir, state)
    }

    fn owner(read: bool, drive: bool, settings: bool, admin: bool) -> Role {
        Role::Owner {
            scopes: OwnerScopes {
                read,
                drive,
                approve: drive,
                settings,
                admin,
            },
            device_id: Some("dev".into()),
            user_id: None,
        }
    }

    fn guest() -> Role {
        Role::Guest {
            conversation_id: "guest-conv".into(),
            allowed_tools: vec![],
            guest_id: None,
            name: None,
        }
    }

    const FORBIDDEN: &str = "Forbidden";
    const DRIVE: &str = "Drive scope required";
    const SETTINGS: &str = "Settings scope required";
    const ADMIN: &str = "Only an administrator's device may do this";

    /// What `role` gets for `cmd`: `None` when it is let through (whatever
    /// the command then makes of its arguments), else the refusal.
    async fn refusal(state: &HttpApiState, role: &Role, cmd: &str, args: Value) -> Option<String> {
        let resp = dispatch(state.clone(), role, cmd, args).await;
        if resp.status() != StatusCode::FORBIDDEN {
            return None;
        }
        let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        Some(v["error"].as_str().unwrap_or_default().to_string())
    }

    /// Every class of command against every kind of caller: a guest, and an
    /// owner's device with read, drive, settings or administrator scope.
    #[tokio::test]
    async fn each_command_class_refuses_who_lacks_its_scope() {
        let (_dir, state) = state();
        let roles = [
            ("guest", guest()),
            ("read", owner(true, false, false, false)),
            ("drive", owner(true, true, false, false)),
            ("settings", owner(true, true, true, false)),
            ("admin", owner(true, true, true, true)),
        ];
        // The command, its arguments, and the refusal for each role above in
        // turn (`None`: let through).
        let none = None::<&str>;
        let cases: Vec<(&str, Value, [Option<&str>; 5])> = vec![
            // Reads.
            (
                "home_snapshot",
                json!({}),
                [Some(FORBIDDEN), none, none, none, none],
            ),
            (
                "db_list_jobs",
                json!({}),
                [Some(FORBIDDEN), none, none, none, none],
            ),
            (
                "settings_get_section",
                json!({ "section": "ui" }),
                [Some(FORBIDDEN), none, none, none, none],
            ),
            (
                "test_host_read",
                json!({}),
                [Some(FORBIDDEN), none, none, none, none],
            ),
            // Drives.
            (
                "core_ephemeral_cancel",
                json!({ "requestId": "r" }),
                [Some(DRIVE), Some(DRIVE), none, none, none],
            ),
            (
                "host_folder_list",
                json!({}),
                [Some(DRIVE), Some(DRIVE), none, none, none],
            ),
            (
                "host_folder_create",
                json!({}),
                [Some(DRIVE), Some(DRIVE), none, none, none],
            ),
            (
                "test_host_drive",
                json!({}),
                [Some(DRIVE), Some(DRIVE), none, none, none],
            ),
            // An owner command this table doesn't name drives.
            (
                "db_delete_job",
                json!({ "id": "j" }),
                [Some(DRIVE), Some(DRIVE), none, none, none],
            ),
            // Settings.
            (
                "generation_spend_reset",
                json!({}),
                [Some(SETTINGS), Some(SETTINGS), Some(SETTINGS), none, none],
            ),
            (
                "settings_update_section",
                json!({ "section": "ui", "value": {} }),
                [Some(SETTINGS), Some(SETTINGS), Some(SETTINGS), none, none],
            ),
            (
                "settings_reset_defaults",
                json!({}),
                [Some(FORBIDDEN), Some(SETTINGS), Some(SETTINGS), none, none],
            ),
            // The administrator's.
            (
                "test_host_admin",
                json!({}),
                [Some(ADMIN), Some(ADMIN), Some(ADMIN), Some(ADMIN), none],
            ),
            // A guest's own chat, and someone else's.
            (
                "chat_cancel_turn",
                json!({ "conversationId": "guest-conv" }),
                [none, Some(FORBIDDEN), none, none, none],
            ),
            (
                "chat_cancel_turn",
                json!({ "conversationId": "owner-conv" }),
                [Some(FORBIDDEN), Some(FORBIDDEN), none, none, none],
            ),
            (
                "db_get_conversation",
                json!({ "id": "owner-conv" }),
                [Some(FORBIDDEN), none, none, none, none],
            ),
            // A song the guest's chat doesn't show.
            (
                "audio_credit",
                json!({ "hash": "not-the-guests" }),
                [Some(FORBIDDEN), none, none, none, none],
            ),
            (
                "audio_score",
                json!({ "hash": "not-the-guests" }),
                [Some(FORBIDDEN), none, none, none, none],
            ),
            (
                "audio_job",
                json!({ "hash": "not-the-guests" }),
                [Some(FORBIDDEN), none, none, none, none],
            ),
        ];
        let mut wrong = Vec::new();
        for (cmd, args, expected) in &cases {
            for ((who, role), want) in roles.iter().zip(expected) {
                let got = refusal(&state, role, cmd, args.clone()).await;
                if got.as_deref() != *want {
                    wrong.push(format!("{cmd} as {who}: got {got:?}, want {want:?}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
