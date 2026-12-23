//! The `code_pr_*` commands' bodies, for one user's sessions: the app's
//! Tauri commands and the host RPC (`owner::host_rpc`, for a browser) both
//! run these, over a [`PrHost`], as `user`. A session is looked up in its
//! user's own tables, so nobody reaches another user's session, and an MCP
//! server they may not use is never asked (`watch::mcp_for`).

use haruspex_core::scope::UserScope;
use serde::Deserialize;

use super::commands::{
    api_for, find, link, origin_repo, session_place, set_auto_fix, set_auto_merge,
};
use super::fix::{take_fix, FixTake};
use super::watch::{mcp_for, try_again, PrHost};
use super::PrApiFactory;
use crate::code::git;
use crate::db::{CodeSessionPr, CodeSessionPrPatch};

/// `code_pr_get`, `code_pr_unlink`, `code_pr_poll_now`.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodePrSessionArgs {
    pub session_id: String,
}

/// `code_pr_link`. `mcp_server_id`: the GitHub MCP server to fall back on
/// when gh can't be used.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodePrLinkArgs {
    pub session_id: String,
    pub url: String,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub mcp_server_id: Option<String>,
}

/// `code_pr_find`.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodePrFindArgs {
    pub session_id: String,
    pub branch: String,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub mcp_server_id: Option<String>,
}

/// `code_pr_set_auto_merge`, `code_pr_set_auto_fix`.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodePrSwitchArgs {
    pub session_id: String,
    pub enabled: bool,
}

/// `user`'s scope, and the GitHub clients their sessions use.
fn scoped(host: &PrHost, user: Option<&str>) -> Result<(UserScope, PrApiFactory), String> {
    let scope = host.scopes.get(user)?;
    let factory = mcp_for(
        &host.factory,
        host.scopes.instance().clone(),
        scope.user_id(),
        scope.db.clone(),
    );
    Ok((scope, factory))
}

/// `id`, when `scope`'s user may use that MCP server.
fn usable(host: &PrHost, scope: &UserScope, id: Option<String>) -> Option<String> {
    id.filter(|id| {
        haruspex_core::tools::mcp::access::server_usable(
            host.scopes.instance(),
            scope.user_id(),
            &scope.db,
            id,
        )
    })
}

/// `code_pr_take_fix`. `max_tries`: Settings → Code → Auto-fix tries.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodePrTakeFixArgs {
    pub session_id: String,
    pub max_tries: u32,
}

/// The session's bound PR, if any.
pub fn get(
    host: &PrHost,
    user: Option<&str>,
    session_id: &str,
) -> Result<Option<CodeSessionPr>, String> {
    host.scopes.get(user)?.db.code_session_pr(session_id)
}

/// Bind the PR at `url` to the session.
pub async fn link_url(
    host: &PrHost,
    user: Option<&str>,
    a: CodePrLinkArgs,
) -> Result<CodeSessionPr, String> {
    let (scope, factory) = scoped(host, user)?;
    let mcp = usable(host, &scope, a.mcp_server_id);
    let (place, root) = session_place(&scope.db, &a.session_id)?;
    let origin = origin_repo(&place, &root).await;
    let api = api_for(&factory, place, &mcp);
    let row = link(&scope.db, &*api, &a.session_id, &a.url, mcp, origin).await?;
    (host.sink)(&scope).changed(&row, None);
    Ok(row)
}

/// After a turn: keep the session's open PR, or bind the open PR for
/// `branch`.
pub async fn find_open(
    host: &PrHost,
    user: Option<&str>,
    a: CodePrFindArgs,
) -> Result<Option<CodeSessionPr>, String> {
    let (scope, factory) = scoped(host, user)?;
    // A bound open PR needs no git or GitHub call at all.
    if let Some(row) = scope.db.code_session_pr(&a.session_id)? {
        if row.is_open() {
            return Ok(Some(row));
        }
    }
    let (place, root) = session_place(&scope.db, &a.session_id)?;
    let default_branch = git::status_in(&place, &root)
        .await
        .ok()
        .flatten()
        .and_then(|s| s.default_branch);
    let origin = origin_repo(&place, &root).await;
    let mcp = usable(host, &scope, a.mcp_server_id);
    let api = api_for(&factory, place, &mcp);
    let row = find(
        &scope.db,
        &*api,
        &a.session_id,
        &a.branch,
        default_branch.as_deref(),
        mcp,
        origin,
    )
    .await?;
    if let Some(row) = &row {
        (host.sink)(&scope).changed(row, None);
    }
    Ok(row)
}

/// The badge's Auto-merge switch.
pub async fn auto_merge(
    host: &PrHost,
    user: Option<&str>,
    a: CodePrSwitchArgs,
) -> Result<CodeSessionPr, String> {
    let (scope, factory) = scoped(host, user)?;
    let (place, _) = session_place(&scope.db, &a.session_id)?;
    let mcp = scope
        .db
        .code_session_pr(&a.session_id)?
        .and_then(|row| row.mcp_server_id);
    let api = api_for(&factory, place, &mcp);
    let row = set_auto_merge(&scope.db, &*api, &a.session_id, a.enabled).await?;
    (host.sink)(&scope).changed(&row, None);
    host.watcher.nudge();
    Ok(row)
}

/// The badge's Auto-fix switch. Turned on with events held, they go to the
/// sink's `pending`: the window that has the session, or the server's
/// Auto-fix.
pub fn auto_fix(
    host: &PrHost,
    user: Option<&str>,
    a: CodePrSwitchArgs,
) -> Result<CodeSessionPr, String> {
    let scope = host.scopes.get(user)?;
    let (row, ready) = set_auto_fix(&scope.db, &a.session_id, a.enabled)?;
    let sink = (host.sink)(&scope);
    sink.changed(&row, None);
    if ready {
        sink.pending(&row);
    }
    Ok(row)
}

/// Take what Auto-fix holds for the session, and what its turn opens with.
/// `max_tries`: Settings → Code → Auto-fix tries.
pub async fn take(
    host: &PrHost,
    user: Option<&str>,
    session_id: &str,
    max_tries: u32,
) -> Result<FixTake, String> {
    let (scope, factory) = scoped(host, user)?;
    let Some(row) = scope.db.code_session_pr(session_id)? else {
        return Ok(FixTake::Nothing);
    };
    if !row.auto_fix || row.pending.is_empty() {
        return Ok(FixTake::Nothing);
    }
    let (place, _) = session_place(&scope.db, session_id)?;
    let api = api_for(&factory, place, &row.mcp_server_id);
    let (take, saved) = take_fix(&scope.db, &*api, session_id, max_tries).await?;
    if let Some(saved) = saved {
        (host.sink)(&scope).changed(&saved, None);
    }
    Ok(take)
}

/// An Auto-fix turn in the session ended, and nobody stopped it: look at the
/// PR now, and count what is still wrong as another try.
pub fn fix_ended(host: &PrHost, user: Option<&str>, session_id: &str) -> Result<(), String> {
    let scope = host.scopes.get(user)?;
    if try_again(&scope.db, session_id)? {
        host.watcher.nudge();
    }
    Ok(())
}

/// Stop watching the session's PR and forget it.
pub fn unlink(host: &PrHost, user: Option<&str>, session_id: &str) -> Result<(), String> {
    let scope = host.scopes.get(user)?;
    scope.db.delete_code_session_pr(session_id)
}

/// Poll the session's PR now: on window focus, and after a turn that pushed.
pub fn poll_now(host: &PrHost, user: Option<&str>, session_id: &str) -> Result<(), String> {
    let scope = host.scopes.get(user)?;
    let patch = CodeSessionPrPatch {
        next_poll_at: Some(None),
        ..Default::default()
    };
    if scope
        .db
        .patch_code_session_pr(session_id, &patch)?
        .is_some()
    {
        host.watcher.nudge();
    }
    Ok(())
}

#[cfg(test)]
#[path = "ops_tests.rs"]
mod tests;
