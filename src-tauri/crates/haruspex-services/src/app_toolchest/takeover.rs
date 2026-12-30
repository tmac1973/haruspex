//! Ending what someone still holds of an app that was taken from them: an
//! admin gave it to someone else, or they may no longer deploy, or are gone.
//!
//! The app has its rightful owner the moment `deploy_owners` changes, and
//! every check reads that table, so nothing here is needed for the one before
//! to be shut out. What is left to end is written down in the same change
//! (`deploy_cleanups`) and done afterwards: their work on the app stops, their
//! projects forget it, and its git token is replaced. App Toolchest may be
//! away meanwhile, so each part is done again until it succeeds.

use std::time::Duration;

use haruspex_core::db::DeployCleanup;
use haruspex_core::events::CoreEvent;

use super::access;
use super::client::AppToolchest;
use super::credentials::{self, scrub};
use super::provision::{self, plainly};
use super::targets::{self, Deploy, CHANGING};
use super::work;
use crate::code::git::Place;
use crate::mcp::server_config::McpServerConfig;

/// Between two looks at what is left.
const PAUSE: Duration = Duration::from_secs(60);

/// One clean-up at a time.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Do what is left on the connected App Toolchest, as far as it goes now.
pub async fn finish(d: &Deploy) -> Result<(), String> {
    finish_where(d, |_| true).await
}

/// Do what is left now, without waiting for it.
pub fn finish_soon(d: &Deploy) {
    let d = d.clone();
    tokio::spawn(async move { said(finish(&d).await) });
}

/// Keep doing what is left, for as long as the server runs. `connect` brings
/// the connection back when it is down.
pub async fn watch<F: std::future::Future<Output = ()>>(d: Deploy, connect: impl Fn() -> F) {
    loop {
        if left(&d) {
            if let Err(e) = finish(&d).await {
                connect().await;
                said(Err(e));
            }
        }
        tokio::time::sleep(PAUSE).await;
    }
}

fn left(d: &Deploy) -> bool {
    let server = d.connection().ok();
    let id = server.as_ref().and_then(McpServerConfig::toolchest_id);
    id.is_some_and(|id| {
        let rows = d.scopes.instance().deploy_cleanups(id);
        !rows.unwrap_or_default().is_empty()
    })
}

fn said(done: Result<(), String>) {
    if let Err(e) = done {
        log::warn!(
            "[app-toolchest] an app's old access is still to be ended: {}",
            scrub(&e)
        );
    }
}

/// Before `app`'s token is given out or used: the one from before its owner
/// changed must be gone, or replacing it would end the new one.
pub(super) async fn finish_first(d: &Deploy, app: &str) -> Result<(), String> {
    finish_where(d, |row| row.app == app && !row.replaced).await
}

async fn finish_where(d: &Deploy, which: impl Fn(&DeployCleanup) -> bool) -> Result<(), String> {
    let d = &Deploy {
        user: None,
        ..d.clone()
    };
    let db = d.scopes.instance();
    let server = d.connection()?;
    let Some(server_id) = server.toolchest_id() else {
        return Ok(());
    };
    // Most of the time there is nothing, and nobody waits for the others.
    if !db.deploy_cleanups(server_id)?.iter().any(&which) {
        return Ok(());
    }
    let _one = ONE.lock().await;
    let mut failed = None;
    let mut rows = db.deploy_cleanups(server_id)?;
    rows.retain(&which);
    for row in &rows {
        // The token first: it is what lets someone in.
        let done = match replace(d, &server, row).await {
            Ok(()) => end(d, &server, row).await,
            Err(e) => {
                let _ = end(d, &server, row).await;
                Err(e)
            }
        };
        match done.and_then(|()| db.drop_deploy_cleanup(row)) {
            Ok(()) => log::info!("[app-toolchest] {}'s old access is ended", row.app),
            Err(e) => failed = Some(e),
        }
    }
    failed.map_or(Ok(()), Err)
}

/// Give the app a new git token, which ends the ones before, and the projects
/// that may still use it the new one.
async fn replace(d: &Deploy, server: &McpServerConfig, row: &DeployCleanup) -> Result<(), String> {
    let _changing = CHANGING.lock().await;
    let db = d.scopes.instance();
    // Another person who had the same app may have been first.
    let now = db.deploy_cleanups(&row.server_id)?;
    let same = |r: &&DeployCleanup| r.app_id == row.app_id && r.user_id == row.user_id;
    if now.iter().find(same).is_none_or(|r| r.replaced) {
        return Ok(());
    }
    let at = AppToolchest::new(&d.mcp, &server.id);
    let found = at.lookup_app(&row.app_id).await.map_err(plainly)?;
    match found.result.as_str() {
        // Nobody gets a token to an app that is still being made.
        "exists" if found.status == "creating" => {}
        "exists" => {
            let app = found.app.as_deref().unwrap_or(&row.app);
            let connection = at.app_connect(app, true).await.map_err(plainly)?;
            credentials::hide_connection(&connection);
            targets::hand_out(d, server, &connection).await?;
        }
        // Its tokens went with it.
        "gone" => {}
        "no_access" => return Err(access::no_access(&row.app)),
        _ => return Err("App Toolchest's answer to apps_lookup couldn't be read.".into()),
    }
    db.deploy_token_replaced(&row.server_id, &row.app_id)
}

/// Stop what the one before does to the app, and have their projects forget
/// it.
async fn end(d: &Deploy, server: &McpServerConfig, row: &DeployCleanup) -> Result<(), String> {
    let user = row.user_id.as_str();
    // They are an admin now, or it is theirs again.
    if access::still_has(d, user, row)? {
        return Ok(());
    }
    // Each part whatever came of the others.
    let mut parts = vec![
        work::stop(user, &row.app).await,
        provision::stop(d, user, &row.app).await,
        forget_projects(d, user, row).await,
    ];
    let at = AppToolchest::new(&d.mcp, &server.id);
    parts.push(work::stop_jobs(&at, user, &row.app).await.map_err(plainly));
    tell(d, user);
    parts.into_iter().collect()
}

/// Have the projects of `user` forget the app, and delete their git access.
async fn forget_projects(d: &Deploy, user: &str, row: &DeployCleanup) -> Result<(), String> {
    // Without files of their own everyone's projects are in one table, and
    // which are whose isn't known.
    let known = d.scopes.instance().get_user(user)?.is_some();
    if !known || !d.scopes.has_user_files() {
        return Ok(());
    }
    let scope = d.scopes.get(Some(user))?;
    for target in scope.db.deploy_targets()? {
        if target.app == row.app && target.toolchest_id.as_deref() == Some(&row.server_id) {
            credentials::remove(&Place::Host, &d.data_dir, &target.id).await?;
            targets::drop_remote(d, user, &target).await;
            scope.db.delete_deploy_target(&target.id)?;
        }
    }
    Ok(())
}

/// Have `user`'s open pages ask again what they may do.
pub fn tell(d: &Deploy, user: &str) {
    if let Ok(scope) = d.scopes.get(Some(user)) {
        scope.events.publish(CoreEvent::AccessChanged {});
    }
}

/// The git access of everything `user` deploys, deleted by the result: read
/// it before they are removed, while their projects can still be.
pub fn access_of(d: &Deploy, user: &str) -> Vec<String> {
    if !d.scopes.has_user_files() {
        return Vec::new();
    }
    let targets = d.scopes.get(Some(user)).and_then(|s| s.db.deploy_targets());
    let targets = targets.unwrap_or_default().into_iter();
    targets.map(|t| t.id).collect()
}

/// Delete the git access `targets` have.
pub async fn forget_access(d: &Deploy, targets: &[String]) {
    for id in targets {
        if let Err(e) = credentials::remove(&Place::Host, &d.data_dir, id).await {
            log::warn!("[app-toolchest] {e}");
        }
    }
}
