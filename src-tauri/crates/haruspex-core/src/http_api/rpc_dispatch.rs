//! Typed `POST /api/v1/rpc/{cmd}` dispatcher directly on `HttpApiState`
//! enforcing `Role::Owner` vs `Role::Guest` RBAC per command.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::chat::ChatSendTurnRequest;
use crate::http_api::auth::Role;
use crate::http_api::routes::{redacted_error, HttpApiState};
use crate::services::home::build_home_snapshot;
use crate::settings::SettingsSection;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConvIdArgs {
    conversation_id: String,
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
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatSteerArgs {
    conversation_id: String,
    content: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InteractionReplyArgs {
    prompt_id: String,
    session_id: String,
    payload: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DbIdArgs {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DbCreateConvArgs {
    id: String,
    title: String,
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
}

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
    value: Value,
}

fn forbidden() -> axum::response::Response {
    (StatusCode::FORBIDDEN, Json(json!({ "error": "Forbidden" }))).into_response()
}

fn bad_args(err: impl std::fmt::Display) -> axum::response::Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": format!("Invalid RPC arguments: {err}") })),
    )
        .into_response()
}

#[allow(clippy::result_large_err)]
fn require_owner(role: &Role) -> Result<(), axum::response::Response> {
    if role.is_owner() {
        Ok(())
    } else {
        Err(forbidden())
    }
}

/// Dispatch `POST /api/v1/rpc/{cmd}` with strict Owner/Guest RBAC enforcement.
pub async fn handle_rpc(
    State(state): State<HttpApiState>,
    peer_ip: Option<axum::Extension<crate::http_api::PeerIp>>,
    headers: HeaderMap,
    Path(cmd): Path<String>,
    Json(args): Json<Value>,
) -> impl IntoResponse {
    let role = match state
        .auth
        .authenticate_request(&headers, peer_ip.map(|e| e.0 .0))
    {
        Ok(r) => r,
        Err(c) => return (c, Json(json!({ "error": "Unauthorized" }))).into_response(),
    };

    match cmd.as_str() {
        // --- Guest-accessible (scoped strictly to the Guest's conversation_id) ---
        "chat_send_turn" => {
            let parsed: ChatSendArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            if !role.can_access_conversation(&parsed.conversation_id) {
                return forbidden();
            }
            let req = ChatSendTurnRequest {
                conversation_id: parsed.conversation_id,
                content: parsed.content,
                workdir: if role.is_owner() {
                    parsed.workdir
                } else {
                    None
                },
                thinking_enabled: parsed.thinking_enabled,
                reasoning_effort: parsed.reasoning_effort,
                custom_instructions: if role.is_owner() {
                    parsed.custom_instructions
                } else {
                    None
                },
            };
            match state
                .chat
                .send_turn(req, Some(Arc::new(state.web_interaction.clone())), None)
            {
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
            if !role.can_access_conversation(&parsed.conversation_id) {
                return forbidden();
            }
            let cancelled = state.chat.cancel_turn(&parsed.conversation_id);
            (StatusCode::OK, Json(json!(cancelled))).into_response()
        }
        "chat_steer_turn" => {
            let parsed: ChatSteerArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            if !role.can_access_conversation(&parsed.conversation_id) {
                return forbidden();
            }
            let steered = state
                .chat
                .steer_turn(&parsed.conversation_id, parsed.content);
            (StatusCode::OK, Json(json!(steered))).into_response()
        }
        "db_get_conversation" => {
            let parsed: DbIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            if !role.can_access_conversation(&parsed.id) {
                return forbidden();
            }
            match state.core.db.get_conversation(&parsed.id) {
                Ok(conv) => (StatusCode::OK, Json(json!(conv))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::NOT_FOUND, &e).into_response(),
            }
        }
        "core_interaction_reply" => {
            let parsed: InteractionReplyArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            if !role.can_access_conversation(&parsed.session_id) {
                return forbidden();
            }
            let ok = state.web_interaction.resolve(
                &parsed.prompt_id,
                &parsed.session_id,
                parsed.payload,
            );
            (StatusCode::OK, Json(json!(ok))).into_response()
        }

        // --- Owner-only RPC commands ---
        "home_snapshot" => {
            if let Err(resp) = require_owner(&role) {
                return resp;
            }
            match build_home_snapshot(&state.core.db) {
                Ok(snap) => (StatusCode::OK, Json(json!(snap))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "db_list_conversations" => {
            if let Err(resp) = require_owner(&role) {
                return resp;
            }
            match state.core.db.list_conversations() {
                Ok(list) => (StatusCode::OK, Json(json!(list))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "db_create_conversation" => {
            if let Err(resp) = require_owner(&role) {
                return resp;
            }
            let parsed: DbCreateConvArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match state.core.db.create_conversation(&parsed.id, &parsed.title) {
                Ok(()) => (StatusCode::OK, Json(json!(null))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "db_delete_conversation" => {
            if let Err(resp) = require_owner(&role) {
                return resp;
            }
            let parsed: DbIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match state.core.db.delete_conversation(&parsed.id) {
                Ok(()) => (StatusCode::OK, Json(json!(null))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "db_search_conversations" => {
            if let Err(resp) = require_owner(&role) {
                return resp;
            }
            let parsed: DbSearchArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match state.core.db.search_conversations(&parsed.query) {
                Ok(list) => (StatusCode::OK, Json(json!(list))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "jobs_run_now" => {
            if let Err(resp) = require_owner(&role) {
                return resp;
            }
            let parsed: JobsRunNowArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match state.jobs.run_now(parsed.job_id, "web") {
                Ok(run_id) => (StatusCode::OK, Json(json!(run_id))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::BAD_REQUEST, &e).into_response(),
            }
        }
        "jobs_cancel_run" => {
            if let Err(resp) = require_owner(&role) {
                return resp;
            }
            let parsed: JobsCancelRunArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            let ok = state.jobs.cancel_run(parsed.run_id);
            (StatusCode::OK, Json(json!(ok))).into_response()
        }
        "jobs_active_runs" | "jobs_list_active" => {
            if let Err(resp) = require_owner(&role) {
                return resp;
            }
            (StatusCode::OK, Json(json!(state.jobs.list_active()))).into_response()
        }
        "settings_get_all" | "settings_load_all" => {
            if let Err(resp) = require_owner(&role) {
                return resp;
            }
            match crate::settings::load_all_frontend(&state.core.db) {
                Ok(snap) => {
                    let raw = serde_json::to_string(&snap).unwrap_or_else(|_| "{}".into());
                    let scrubbed = state.core.redactor.redact(&raw);
                    let val: Value = serde_json::from_str(&scrubbed).unwrap_or(json!({}));
                    (StatusCode::OK, Json(val)).into_response()
                }
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "settings_reset_defaults" => {
            if let Err(resp) = require_owner(&role) {
                return resp;
            }
            match crate::settings::reset_frontend_defaults(&state.core.db) {
                Ok(()) => (StatusCode::OK, Json(json!(null))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "code_session_list" => {
            if let Err(resp) = require_owner(&role) {
                return resp;
            }
            match state.core.db.list_code_sessions() {
                Ok(list) => (StatusCode::OK, Json(json!(list))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "code_session_load" => {
            if let Err(resp) = require_owner(&role) {
                return resp;
            }
            let parsed: DbIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match state.core.db.load_code_session(&parsed.id) {
                Ok(row) => (StatusCode::OK, Json(json!(row))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::NOT_FOUND, &e).into_response(),
            }
        }
        "core_run_python" => {
            if let Err(resp) = require_owner(&role) {
                return resp;
            }
            let req: crate::tools::native::python::PythonExecutionRequest =
                match serde_json::from_value(args) {
                    Ok(v) => v,
                    Err(e) => return bad_args(e),
                };
            match state.core.run_python(req).await {
                Ok(res) => (StatusCode::OK, Json(json!(res))).into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "core_reset_python" => {
            if let Err(resp) = require_owner(&role) {
                return resp;
            }
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct SessionArgs {
                session_id: String,
            }
            let parsed: SessionArgs = match serde_json::from_value(args) {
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
            if let Err(resp) = require_owner(&role) {
                return resp;
            }
            let parsed: SettingsSectionArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match crate::settings::get_section_value(&state.core.db, parsed.section) {
                Ok(val) => (
                    StatusCode::OK,
                    Json(json!({ "section": parsed.section, "value": val })),
                )
                    .into_response(),
                Err(e) => redacted_error(&state.core, StatusCode::INTERNAL_SERVER_ERROR, &e)
                    .into_response(),
            }
        }
        "settings_update_section" => {
            if let Err(resp) = require_owner(&role) {
                return resp;
            }
            let parsed: SettingsUpdateArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return bad_args(e),
            };
            match crate::settings::put_section_value(&state.core.db, parsed.section, &parsed.value)
            {
                Ok(()) => {
                    let _ = state
                        .core
                        .events
                        .publish(crate::events::CoreEvent::SettingsChanged {
                            section: parsed.section.as_str().to_string(),
                        });
                    (StatusCode::OK, Json(json!(null))).into_response()
                }
                Err(e) => redacted_error(&state.core, StatusCode::BAD_REQUEST, &e).into_response(),
            }
        }
        _ => {
            if !role.is_owner() {
                return forbidden();
            }
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": format!("Unknown RPC command: {cmd}") })),
            )
                .into_response()
        }
    }
}
