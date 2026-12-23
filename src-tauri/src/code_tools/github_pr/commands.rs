//! The badge's commands for the window. Their bodies are services'
//! `code::github_pr::ops`, which the host RPC runs for a browser too.

use super::watch::pr_host;
use crate::db::CodeSessionPr;
use haruspex_services::code::github_pr::fix::FixTake;
use haruspex_services::code::github_pr::ops::{
    self, CodePrFindArgs, CodePrLinkArgs, CodePrSwitchArgs,
};

// The desktop has one user: the instance's own.
const ME: Option<&str> = None;

/// The session's bound PR, if any.
#[tauri::command]
pub async fn code_pr_get(
    app: tauri::AppHandle,
    session_id: String,
) -> Result<Option<CodeSessionPr>, String> {
    ops::get(&pr_host(&app), ME, &session_id)
}

/// Bind the PR at `url` to the session. `mcp_server_id`: the GitHub MCP
/// server to fall back on when gh can't be used.
#[tauri::command]
pub async fn code_pr_link(
    app: tauri::AppHandle,
    session_id: String,
    url: String,
    mcp_server_id: Option<String>,
) -> Result<CodeSessionPr, String> {
    let args = CodePrLinkArgs {
        session_id,
        url,
        mcp_server_id,
    };
    ops::link_url(&pr_host(&app), ME, args).await
}

/// After a turn: keep the session's open PR, or bind the open PR for
/// `branch`.
#[tauri::command]
pub async fn code_pr_find(
    app: tauri::AppHandle,
    session_id: String,
    branch: String,
    mcp_server_id: Option<String>,
) -> Result<Option<CodeSessionPr>, String> {
    let args = CodePrFindArgs {
        session_id,
        branch,
        mcp_server_id,
    };
    ops::find_open(&pr_host(&app), ME, args).await
}

/// The badge's Auto-merge switch.
#[tauri::command]
pub async fn code_pr_set_auto_merge(
    app: tauri::AppHandle,
    session_id: String,
    enabled: bool,
) -> Result<CodeSessionPr, String> {
    let args = CodePrSwitchArgs {
        session_id,
        enabled,
    };
    ops::auto_merge(&pr_host(&app), ME, args).await
}

/// The badge's Auto-fix switch.
#[tauri::command]
pub async fn code_pr_set_auto_fix(
    app: tauri::AppHandle,
    session_id: String,
    enabled: bool,
) -> Result<CodeSessionPr, String> {
    let args = CodePrSwitchArgs {
        session_id,
        enabled,
    };
    ops::auto_fix(&pr_host(&app), ME, args)
}

/// Take what Auto-fix holds for the session, and what its turn opens
/// with. `max_tries`: Settings → Code → Auto-fix tries.
#[tauri::command]
pub async fn code_pr_take_fix(
    app: tauri::AppHandle,
    session_id: String,
    max_tries: u32,
) -> Result<FixTake, String> {
    ops::take(&pr_host(&app), ME, &session_id, max_tries).await
}

/// An Auto-fix turn in the session ended, and nobody stopped it.
#[tauri::command]
pub async fn code_pr_fix_ended(app: tauri::AppHandle, session_id: String) -> Result<(), String> {
    ops::fix_ended(&pr_host(&app), ME, &session_id)
}

/// Stop watching the session's PR and forget it.
#[tauri::command]
pub async fn code_pr_unlink(app: tauri::AppHandle, session_id: String) -> Result<(), String> {
    ops::unlink(&pr_host(&app), ME, &session_id)
}
