pub use haruspex_services::code::github_pr::commands::*;

use super::autofix::TakeResult;
use super::watch::{AppSink, PrSink, PrWatcher};
use super::*;
use crate::code_tools::git;
use crate::db::{CodeSessionPr, Database};

/// The session's bound PR, if any.
#[tauri::command]
pub async fn code_pr_get(
    db: tauri::State<'_, Database>,
    session_id: String,
) -> Result<Option<CodeSessionPr>, String> {
    db.code_session_pr(&session_id)
}

/// Bind the PR at `url` to the session. `mcp_server_id`: the GitHub MCP
/// server to fall back on when gh can't be used.
#[tauri::command]
pub async fn code_pr_link(
    db: tauri::State<'_, Database>,
    factory: tauri::State<'_, PrApiFactory>,
    session_id: String,
    url: String,
    mcp_server_id: Option<String>,
) -> Result<CodeSessionPr, String> {
    let (place, root) = session_place(&db, &session_id)?;
    let origin = origin_repo(&place, &root).await;
    let api = api_for(&factory, place, &mcp_server_id);
    Ok(link(&db, &*api, &session_id, &url, mcp_server_id, origin).await?)
}

/// After a turn: keep the session's open PR, or bind the open PR for
/// `branch`.
#[tauri::command]
pub async fn code_pr_find(
    db: tauri::State<'_, Database>,
    factory: tauri::State<'_, PrApiFactory>,
    session_id: String,
    branch: String,
    mcp_server_id: Option<String>,
) -> Result<Option<CodeSessionPr>, String> {
    // A bound open PR needs no git or GitHub call at all.
    if let Some(row) = db.code_session_pr(&session_id)? {
        if row.is_open() {
            return Ok(Some(row));
        }
    }
    let (place, root) = session_place(&db, &session_id)?;
    let default_branch = git::status_in(&place, &root)
        .await
        .ok()
        .flatten()
        .and_then(|s| s.default_branch);
    let origin = origin_repo(&place, &root).await;
    let api = api_for(&factory, place, &mcp_server_id);
    Ok(find(
        &db,
        &*api,
        &session_id,
        &branch,
        default_branch.as_deref(),
        mcp_server_id,
        origin,
    )
    .await?)
}

/// The badge's Auto-merge switch.
#[tauri::command]
pub async fn code_pr_set_auto_merge(
    db: tauri::State<'_, Database>,
    factory: tauri::State<'_, PrApiFactory>,
    watcher: tauri::State<'_, std::sync::Arc<PrWatcher>>,
    session_id: String,
    enabled: bool,
) -> Result<CodeSessionPr, String> {
    let (place, _) = session_place(&db, &session_id)?;
    let mcp = db
        .code_session_pr(&session_id)?
        .and_then(|row| row.mcp_server_id);
    let api = api_for(&factory, place, &mcp);
    let row = set_auto_merge(&db, &*api, &session_id, enabled).await?;
    watcher.nudge();
    Ok(row)
}

/// The badge's Auto-fix switch.
#[tauri::command]
pub async fn code_pr_set_auto_fix(
    app: tauri::AppHandle,
    db: tauri::State<'_, Database>,
    session_id: String,
    enabled: bool,
) -> Result<CodeSessionPr, String> {
    let (row, ready) = set_auto_fix(&db, &session_id, enabled)?;
    // Every window's badge, and then the window that has the session.
    let sink = AppSink(app);
    sink.changed(&row, None);
    if ready {
        sink.pending(&row);
    }
    Ok(row)
}

/// Take what Auto-fix holds for the session. `max_tries`: Settings → Code →
/// Auto-fix tries.
#[tauri::command]
pub async fn code_pr_take_pending(
    app: tauri::AppHandle,
    db: tauri::State<'_, Database>,
    factory: tauri::State<'_, PrApiFactory>,
    session_id: String,
    max_tries: u32,
) -> Result<TakeResult, String> {
    let Some(row) = db.code_session_pr(&session_id)? else {
        return Ok(TakeResult::Nothing);
    };
    if !row.auto_fix || row.pending.is_empty() {
        return Ok(TakeResult::Nothing);
    }
    let (place, _) = session_place(&db, &session_id)?;
    let api = api_for(&factory, place, &row.mcp_server_id);
    let (result, saved) = take_pending(&db, &*api, &session_id, max_tries).await?;
    if let Some(saved) = saved {
        AppSink(app).changed(&saved, None);
    }
    Ok(result)
}

/// The failed logs of a session's PR's checks, for the Auto-fix message.
#[tauri::command]
pub async fn code_pr_failed_logs(
    db: tauri::State<'_, Database>,
    factory: tauri::State<'_, PrApiFactory>,
    session_id: String,
    checks: Vec<PrCheck>,
) -> Result<Vec<CheckLog>, String> {
    let row = db
        .code_session_pr(&session_id)?
        .ok_or_else(|| "This session has no PR.".to_string())?;
    let (place, _) = session_place(&db, &session_id)?;
    let api = api_for(&factory, place, &row.mcp_server_id);
    Ok(failed_logs(&*api, row.via, &row.repo, checks).await)
}

/// Stop watching the session's PR and forget it.
#[tauri::command]
pub async fn code_pr_unlink(
    db: tauri::State<'_, Database>,
    session_id: String,
) -> Result<(), String> {
    db.delete_code_session_pr(&session_id)
}
