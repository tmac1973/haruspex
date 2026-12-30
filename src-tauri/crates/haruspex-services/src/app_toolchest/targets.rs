//! Which App Toolchest app a project deploys to: finding it for a session,
//! giving it new git access, and forgetting it. Making one is
//! [`super::provision`]'s.

use std::path::PathBuf;

use haruspex_core::db::types::CodeLocation;
use haruspex_core::db::{DeployTarget, UserDb};
use haruspex_core::scope::{UserScope, UserScopes};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::client::{AppToolchest, ClientError};
use super::credentials::{self, scrub};
use super::provision::plainly;
use super::publish::{self, DeployProblem};
use super::rules::is_commit;
use super::types::AppConnection;
use crate::code::git::{self, Place, GIT_TIMEOUT};
use crate::mcp::own_ca::same_origin;
use crate::mcp::server_config::McpServerConfig;
use crate::mcp::McpSupervisor;

/// Said when a token couldn't be revoked: the project no longer has it.
const STILL_VALID: &str = "Its git token stays valid until you revoke it in App Toolchest.";

/// Why the server knows nothing of `app` for this connection.
pub(super) fn no_grant(app: &str) -> String {
    format!(
        "Haruspex may not use {app}. In App Toolchest, open Connections and allow it for \
         Haruspex, then reconnect. If {app} isn't listed there, it was deleted."
    )
}

/// One change to targets at a time: a new token goes to every project of an
/// app, and whether a project is an app's last is read before it is forgotten.
pub(super) static CHANGING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What the deploy commands run over.
#[derive(Clone)]
pub struct Deploy {
    pub scopes: UserScopes,
    pub mcp: McpSupervisor,
    /// The instance's data folder.
    pub data_dir: PathBuf,
    /// The server user whose projects these are; none on the desktop.
    pub user: Option<String>,
}

/// A session of the caller's.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DeploySessionArgs {
    pub session_id: String,
}

/// What a change to a project's target did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DeployChanged {
    /// The target now; none once forgotten.
    pub target: Option<DeployTarget>,
    /// What the user should know, when it didn't all go through.
    pub notice: Option<String>,
}

impl Deploy {
    pub(super) fn scope(&self) -> Result<UserScope, String> {
        self.scopes.get(self.user.as_deref())
    }

    /// The App Toolchest connection.
    pub(super) fn connection(&self) -> Result<McpServerConfig, String> {
        super::saved_connection(self.scopes.instance())
            .ok_or_else(|| "Connect App Toolchest in Settings → Code first.".to_string())
    }

    /// The App Toolchest connection's MCP server.
    pub(super) fn server(&self) -> Result<String, String> {
        Ok(self.connection()?.id)
    }

    pub(super) fn session(&self, id: &str) -> Result<CodeLocation, String> {
        let row = self
            .scope()?
            .db
            .load_code_session(id)
            .map_err(|_| "That Code session isn't here.".to_string())?;
        Ok(CodeLocation {
            wsl_distro: row.wsl_distro,
            root: row.root,
        })
    }

    /// The session's target, or why it has none.
    pub(super) async fn required(&self, session_id: &str) -> Result<DeployTarget, String> {
        let at = self.session(session_id)?;
        of_folder(&self.scope()?.db, &at)
            .await?
            .ok_or_else(|| "This project doesn't deploy to App Toolchest.".to_string())
    }

    /// Every user's targets for the app at `git_url`. They share the
    /// connection, so a token replaced for one is replaced for all.
    fn sharing(&self, git_url: &str) -> Result<Vec<(UserDb, DeployTarget)>, String> {
        let mut found = Vec::new();
        for scope in self.scopes.all() {
            for target in scope.db.deploy_targets()? {
                if target.git_url == git_url {
                    found.push((scope.db.clone(), target));
                }
            }
        }
        Ok(found)
    }

    /// Revoke the app's tokens when no project uses them. A new one is made
    /// in passing and thrown away: the server has no call that only revokes.
    pub(super) async fn revoke_unused(&self, app: &str, git_url: &str) -> Result<(), String> {
        if !self.sharing(git_url)?.is_empty() {
            return Ok(());
        }
        let server = self.server()?;
        let connection = AppToolchest::new(&self.mcp, &server)
            .app_connect(app, true)
            .await?;
        credentials::hide_connection(&connection);
        Ok(())
    }
}

/// The key of the repository `at` is in; none outside one.
pub(super) async fn repo_dir(place: &Place, folder: &str) -> Result<Option<String>, String> {
    Ok(git::locate(place, folder)
        .await?
        .map(|(_, common, _)| place.canonical(&common)))
}

/// The target of the repository `at` is in.
pub async fn of_folder(db: &UserDb, at: &CodeLocation) -> Result<Option<DeployTarget>, String> {
    let place = Place::new(at.wsl_distro.clone());
    if !place.available().await {
        return Ok(None);
    }
    match repo_dir(&place, &at.root).await? {
        Some(dir) => db.deploy_target(&dir, at.wsl_distro.as_deref()),
        None => Ok(None),
    }
}

/// The app the session's project deploys to.
pub async fn get(d: &Deploy, session_id: &str) -> Result<Option<DeployTarget>, String> {
    let at = d.session(session_id)?;
    of_folder(&d.scope()?.db, &at).await
}

/// Put `connection` in place for `target`: its credential, its repository's
/// settings and remote, and its row.
async fn give(
    d: &Deploy,
    db: &UserDb,
    target: &DeployTarget,
    server: &McpServerConfig,
    connection: &AppConnection,
) -> Result<DeployTarget, String> {
    let place = Place::new(target.wsl_distro.clone());
    let (data, ca) = (&d.data_dir, server.own_ca());
    let access = credentials::save(&place, data, &target.id, connection, ca).await?;
    let (dir, now) = (&target.repo_dir, &connection.git_url);
    credentials::set_remote(&place, dir, now, Some(&target.git_url)).await?;
    if *now != target.git_url {
        credentials::unconfigure(&place, dir, &target.git_url).await?;
    }
    credentials::configure(&place, dir, now, &access).await?;
    let mut target = target.clone();
    target.server_id.clone_from(&server.id);
    if let Some(id) = server.toolchest_id() {
        target.toolchest_id = Some(id.to_string());
    }
    target.git_url.clone_from(now);
    db.put_deploy_target(&target)?;
    Ok(target)
}

/// Get the session's project a new git token. The old one is revoked, so
/// every other project of the app gets the new one too.
pub async fn reconnect(d: &Deploy, session_id: &str) -> Result<DeployChanged, String> {
    let _one = CHANGING.lock().await;
    let own = d.required(session_id).await?;
    renew(d, &own).await
}

/// What to say when a call about `app` failed.
async fn refusal(at: &AppToolchest<'_>, app: &str, e: ClientError) -> String {
    let said = plainly(e.clone());
    match publish::why(at, app, e).await.0 {
        DeployProblem::NoGrant => no_grant(app),
        _ => said,
    }
}

/// That the connected server's app is the one `own` deploys to, when the
/// server may be another: it has another address, or another id. Without an
/// id on both sides, the project must have one of the app's commits.
async fn check_same_app(
    at: &AppToolchest<'_>,
    server: &McpServerConfig,
    own: &DeployTarget,
) -> Result<(), String> {
    let app = &own.app;
    match (own.toolchest_id.as_deref(), server.toolchest_id()) {
        (Some(before), Some(now)) if before == now => return Ok(()),
        (Some(_), Some(_)) => {
            return Err(format!(
                "Haruspex is connected to another App Toolchest than the one {app} is on. \
                 Connect to that one, or forget the app here and set it up again."
            ))
        }
        _ if same_origin(&own.git_url, server.remote_url().unwrap_or_default()) => return Ok(()),
        _ => {}
    }
    let sync = match at.app_sync_status(app).await {
        Ok(sync) => sync,
        Err(e) => return Err(refusal(at, app, e).await),
    };
    let mut commits: Vec<String> = [sync.main_head, sync.preview_commit]
        .into_iter()
        .flatten()
        .collect();
    // The project may be behind the app; what was live once is older.
    if let Ok(past) = at.app_promotions(app).await {
        commits.extend(past.promotions.into_iter().map(|p| p.commit));
    }
    let place = Place::new(own.wsl_distro.clone());
    for commit in commits.iter().filter(|c| is_commit(c)) {
        let object = format!("{commit}^{{commit}}");
        let args = ["cat-file", "-e", &object];
        if git::run(&place, &own.repo_dir, &args, GIT_TIMEOUT, false)
            .await?
            .ok
        {
            return Ok(());
        }
    }
    Err(format!(
        "App Toolchest has a new address, and this project has none of the commits of its \
         {app}. It may be another app, so nothing was changed."
    ))
}

/// A new token for `own`, which needn't be saved yet, and for every other
/// project of its app. Called with [`CHANGING`] held.
pub(super) async fn renew(d: &Deploy, own: &DeployTarget) -> Result<DeployChanged, String> {
    let server = d.connection()?;
    let at = AppToolchest::new(&d.mcp, &server.id);
    // Before the token is replaced: on another server, the app of that name
    // is somebody else's.
    check_same_app(&at, &server, own).await?;
    let connection = match at.app_connect(&own.app, true).await {
        Ok(connection) => connection,
        Err(e) => return Err(refusal(&at, &own.app, e).await),
    };
    credentials::hide_connection(&connection);

    let mine = give(d, &d.scope()?.db, own, &server, &connection).await;
    let mut missed = Vec::new();
    for (db, target) in d.sharing(&own.git_url)? {
        if target.id == own.id {
            continue;
        }
        let given = give(d, &db, &target, &server, &connection).await;
        if let Err(e) = given {
            log::warn!(
                "[app-toolchest] a project missed its new token: {}",
                scrub(&e)
            );
            missed.push(target.repo_dir);
        }
    }
    Ok(DeployChanged {
        target: Some(mine.map_err(|e| scrub(&e))?),
        notice: (!missed.is_empty()).then(|| {
            format!(
                "These projects still have the old token and need to be connected again: {}",
                missed.join(", ")
            )
        }),
    })
}

/// Forget which app the session's project deploys to. The app stays, and so
/// does the project's code.
pub async fn forget(d: &Deploy, session_id: &str) -> Result<DeployChanged, String> {
    let _one = CHANGING.lock().await;
    let target = d.required(session_id).await?;
    let place = Place::new(target.wsl_distro.clone());
    let (dir, url) = (&target.repo_dir, &target.git_url);
    credentials::remove_remote(&place, dir, url).await?;
    credentials::unconfigure(&place, dir, url).await?;
    credentials::remove(&place, &d.data_dir, &target.id).await?;
    d.scope()?.db.delete_deploy_target(&target.id)?;
    // Last, so that a server which is away doesn't keep the project tied.
    let notice = d.revoke_unused(&target.app, url).await.err().map(|e| {
        log::warn!(
            "[app-toolchest] {}'s token wasn't revoked: {}",
            target.app,
            scrub(&e)
        );
        STILL_VALID.to_string()
    });
    Ok(DeployChanged {
        target: None,
        notice,
    })
}

/// At launch: keep every project's token out of logs and command output.
pub async fn hide_saved_tokens(scopes: &UserScopes, data_dir: &std::path::Path) {
    let wsl: Vec<String> = scopes
        .all()
        .iter()
        .flat_map(|s| s.db.deploy_targets().unwrap_or_default())
        .filter(|t| t.wsl_distro.is_some())
        .map(|t| t.id)
        .collect();
    credentials::hide_saved(data_dir, &wsl).await;
}
