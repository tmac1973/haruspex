//! Owner-only HTTP RPC handlers for Notebooks and Notebook chat.

use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::chat::ChatSendTurnRequest;
use crate::db::notebook_rows::RowOp;
use crate::db::NewCard;
use crate::http_api::routes::{redacted_error, HttpApiState};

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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListArgs {
    #[serde(default)]
    include_deleted: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdArgs {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateArgs {
    title: String,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateArgs {
    id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    pinned: Option<bool>,
    #[serde(default)]
    tags: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CardIdArgs {
    card_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CardAddArgs {
    notebook_id: String,
    #[serde(default)]
    after_card_id: Option<String>,
    card: NewCard,
    source: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CardUpdateArgs {
    card_id: String,
    expected_version: i64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    meta: Option<String>,
    source: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CardMoveArgs {
    card_id: String,
    #[serde(default)]
    after_card_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RowsGetArgs {
    card_id: String,
    #[serde(default)]
    offset: i64,
    #[serde(default = "default_rows_limit")]
    limit: i64,
}

fn default_rows_limit() -> i64 {
    200
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RowsApplyArgs {
    card_id: String,
    expected_version: i64,
    ops: Vec<RowOp>,
    source: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ColumnsSetArgs {
    card_id: String,
    expected_version: i64,
    columns: String,
    source: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevisionIdArgs {
    revision_id: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RollbackArgs {
    card_id: String,
    revision_id: i64,
    source: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchArgs {
    query: String,
    #[serde(default = "default_search_limit")]
    limit: i64,
}

fn default_search_limit() -> i64 {
    50
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NotebookIdArgs {
    notebook_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NotebookChatSendArgs {
    notebook_id: String,
    content: String,
}

/// Dispatch Notebook Owner RPCs. Returns `None` if `cmd` is not a notebook command.
pub fn dispatch(state: &HttpApiState, cmd: &str, args: Value) -> Option<axum::response::Response> {
    let db = &state.core.db;
    let resp = match cmd {
        "notebook_list" => {
            let a: ListArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_list(a.include_deleted) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_get" => {
            let a: IdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_get(&a.id) {
                Ok(v) => ok_json(v),
                Err(e) => redacted_error(&state.core, StatusCode::NOT_FOUND, &e).into_response(),
            }
        }
        "notebook_create" => {
            let a: CreateArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_create(&a.title, &a.tags) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_update" => {
            let a: UpdateArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_update(&a.id, a.title.as_deref(), a.pinned, a.tags.as_deref()) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_delete" => {
            let a: IdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_set_deleted(&a.id, true) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_restore" => {
            let a: IdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_set_deleted(&a.id, false) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_purge" => {
            let a: IdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_purge(&a.id) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_card_get" => {
            let a: CardIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_card_get(&a.card_id) {
                Ok(v) => ok_json(v),
                Err(e) => redacted_error(&state.core, StatusCode::NOT_FOUND, &e).into_response(),
            }
        }
        "notebook_card_add" => {
            let a: CardAddArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_card_add(
                &a.notebook_id,
                a.after_card_id.as_deref(),
                &a.card,
                &a.source,
            ) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_card_update" => {
            let a: CardUpdateArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_card_update(
                &a.card_id,
                a.expected_version,
                a.title.as_deref(),
                a.body.as_deref(),
                a.meta.as_deref(),
                &a.source,
            ) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_card_move" => {
            let a: CardMoveArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_card_move(&a.card_id, a.after_card_id.as_deref()) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_card_delete" => {
            let a: CardIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_card_set_deleted(&a.card_id, true) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_card_restore" => {
            let a: CardIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_card_set_deleted(&a.card_id, false) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_card_purge" => {
            let a: CardIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_card_purge(&a.card_id) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_rows_get" => {
            let a: RowsGetArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_rows_get(&a.card_id, a.offset, a.limit) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_rows_apply" => {
            let a: RowsApplyArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_rows_apply(&a.card_id, a.expected_version, &a.ops, &a.source) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_columns_set" => {
            let a: ColumnsSetArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_columns_set(&a.card_id, a.expected_version, &a.columns, &a.source) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_card_history" => {
            let a: CardIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_card_history(&a.card_id) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_card_revision" => {
            let a: RevisionIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_card_revision(a.revision_id) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_card_rollback" => {
            let a: RollbackArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_card_rollback(&a.card_id, a.revision_id, &a.source) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_search_keyword" | "notebook_search" => {
            let a: SearchArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_search_keyword(&a.query, a.limit) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_trash_list" => match db.notebook_trash_list() {
            Ok(v) => ok_json(v),
            Err(e) => err_500(state, &e),
        },
        "notebook_link_status_get" => {
            let a: NotebookIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.notebook_link_status_get(&a.notebook_id) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_conversation" => {
            let a: NotebookIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match db.conversation_for_notebook(&a.notebook_id) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "notebook_chat_send" => {
            let a: NotebookChatSendArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            let conversation_id = match db.conversation_for_notebook(&a.notebook_id) {
                Ok(id) => id,
                Err(e) => return Some(err_500(state, &e)),
            };
            let req = ChatSendTurnRequest {
                conversation_id,
                content: a.content,
                workdir: None,
                thinking_enabled: None,
                reasoning_effort: None,
                custom_instructions: Some(format!(
                    "You are assisting with Notebook ID `{}`. Use the notebook tools to read or update its cards when helpful.",
                    a.notebook_id
                )),
            };
            match state
                .chat
                .send_turn(req, Some(Arc::new(state.web_interaction.clone())), None)
            {
                Ok(ack) => ok_json(ack),
                Err(e) => err_500(state, &e),
            }
        }
        _ => return None,
    };
    Some(resp)
}
