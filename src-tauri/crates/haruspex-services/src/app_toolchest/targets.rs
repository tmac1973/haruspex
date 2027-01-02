//! Which App Toolchest app a project deploys to: finding it for a session,
//! giving it new git access, and forgetting it. Making one is
//! [`super::provision`]'s.

use std::path::PathBuf;

use haruspex_core::db::types::CodeLocation;
use haruspex_core::db::{DeployTarget, InstanceDb, UserDb};
use haruspex_core::scope::{UserScope, UserScopes};
use haruspex_core::workspaces::Workspaces;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::access::{self, Standing};
use super::client::{AppToolchest, ClientError};
use super::credentials::{self, scrub};
use super::provision::plainly;
use super::publish::{self, DeployProblem};
use super::rules::is_commit;
use super::types::AppConnection;
use crate::code::git::{self, Place, GIT_TIMEOUT};
use crate::command_sandbox::{with_worktrees, Confine};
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
    pub folders: UserFolders,
}

/// What the sandbox shows of the disk to git at work on a server user's
/// project. Empty where there are no users.
#[derive(Clone, Default)]
pub struct UserFolders {
    /// Where each user's own folder is.
    pub workspaces: Option<Workspaces>,
    /// The server's own folders.
    pub hidden: Vec<PathBuf>,
}

impl UserFolders {
    /// Where git runs for `user` on this computer: in the sandbox, writing
    /// only in their own folders, for a server user who isn't an admin.
    pub fn place_for(&self, db: &InstanceDb, user: Option<&str>) -> Result<Place, String> {
        let user = match user {
            Some(id) if access::is_held(db, user)? => id,
            _ => return Ok(Place::Host),
        };
        let roots = match &self.workspaces {
            Some(workspaces) => workspaces.roots_for(db, user)?.unwrap_or_default(),
            None => Vec::new(),
        };
        let there: Vec<PathBuf> = roots.into_iter().filter(|r| r.is_dir()).collect();
        if there.is_empty() {
            return Err("None of your folders is there yet: ask an admin to make it.".into());
        }
        Ok(Place::Held(Box::new(Confine {
            writable: with_worktrees(&there),
            hidden: self.hidden.clone(),
            home: std::env::var_os("HOME").map(PathBuf::from),
            no_network: true,
            ..Confine::default()
        })))
    }
}

/// A project of any user's that deploys to an app.
struct Sharing {
    user: Option<String>,
    db: UserDb,
    target: DeployTarget,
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

    /// Where git runs for the caller's projects.
    pub(super) fn place(&self, wsl_distro: Option<&str>) -> Result<Place, String> {
        self.place_of(self.user.as_deref(), wsl_distro)
    }

    /// Where git runs for `user`'s projects, whoever asks. Read anew each
    /// time: what they may reach can change.
    fn place_of(&self, user: Option<&str>, wsl_distro: Option<&str>) -> Result<Place, String> {
        let db = self.scopes.instance();
        if wsl_distro.is_some() && access::is_held(db, user)? {
            return Err("A project in WSL can't be deployed from a browser yet.".into());
        }
        match wsl_distro {
            Some(distro) => Ok(Place::new(Some(distro.to_string()))),
            None => self.folders.place_for(db, user),
        }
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

    /// The target of the repository `at` is in, whoever its app belongs to.
    pub(super) async fn target_at(
        &self,
        at: &CodeLocation,
    ) -> Result<Option<DeployTarget>, String> {
        let place = self.place(at.wsl_distro.as_deref())?;
        of_folder(&place, &self.scope()?.db, at).await
    }

    /// The session's target, or why it has none.
    async fn saved(&self, session_id: &str) -> Result<DeployTarget, String> {
        access::may_deploy(self)?;
        let at = self.session(session_id)?;
        self.target_at(&at)
            .await?
            .ok_or_else(|| "This project doesn't deploy to App Toolchest.".to_string())
    }

    /// The session's target, whose app the caller may use.
    pub(super) async fn required(&self, session_id: &str) -> Result<DeployTarget, String> {
        let target = self.saved(session_id).await?;
        access::may_use(self, &target.app).await?;
        Ok(target)
    }

    /// Every user's targets for the app at `git_url`. They share the
    /// connection, so a token replaced for one is replaced for all.
    fn sharing(&self, git_url: &str) -> Result<Vec<Sharing>, String> {
        self.targets_that(|t| t.git_url == git_url)
    }

    fn targets_that(&self, which: impl Fn(&DeployTarget) -> bool) -> Result<Vec<Sharing>, String> {
        let mut found = Vec::new();
        for scope in self.scopes.all() {
            for target in scope.db.deploy_targets()? {
                if which(&target) {
                    found.push(Sharing {
                        user: scope.user_id().map(str::to_string),
                        db: scope.db.clone(),
                        target,
                    });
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

/// The target `db` has for the repository `at` is in, whose git runs at
/// `place`.
pub async fn of_folder(
    place: &Place,
    db: &UserDb,
    at: &CodeLocation,
) -> Result<Option<DeployTarget>, String> {
    if !place.available().await {
        return Ok(None);
    }
    match repo_dir(place, &at.root).await? {
        Some(dir) => db.deploy_target(&dir, at.wsl_distro.as_deref()),
        None => Ok(None),
    }
}

/// The app the session's project deploys to.
pub async fn get(d: &Deploy, session_id: &str) -> Result<Option<DeployTarget>, String> {
    access::may_deploy(d)?;
    let at = d.session(session_id)?;
    let Some(target) = d.target_at(&at).await? else {
        return Ok(None);
    };
    Ok(match access::standing(d, &target.app).await? {
        Standing::SomeoneElses => None,
        _ => Some(target),
    })
}

/// Put `connection` in place for `target`: its credential, its repository's
/// settings and remote, and its row.
async fn give(
    d: &Deploy,
    (user, db): (Option<&str>, &UserDb),
    target: &DeployTarget,
    server: &McpServerConfig,
    connection: &AppConnection,
) -> Result<DeployTarget, String> {
    let place = d.place_of(user, target.wsl_distro.as_deref())?;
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
    d: &Deploy,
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
    let place = d.place(own.wsl_distro.as_deref())?;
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
/// project of its app whose user may use it. Called with [`CHANGING`] held,
/// for a caller who may use the app.
pub(super) async fn renew(d: &Deploy, own: &DeployTarget) -> Result<DeployChanged, String> {
    let server = d.connection()?;
    let at = AppToolchest::new(&d.mcp, &server.id);
    // Before the token is replaced: on another server, the app of that name
    // is somebody else's.
    check_same_app(d, &at, &server, own).await?;
    let connection = match at.app_connect(&own.app, true).await {
        Ok(connection) => connection,
        Err(e) => return Err(refusal(&at, &own.app, e).await),
    };
    credentials::hide_connection(&connection);

    let caller = d.user.as_deref();
    let held = access::is_held(d.scopes.instance(), caller)?;
    let mine = give(d, (caller, &d.scope()?.db), own, &server, &connection).await;
    let mut missed = Vec::new();
    for Sharing { user, db, target } in d.sharing(&own.git_url)? {
        if target.id == own.id {
            continue;
        }
        let user = user.as_deref();
        let given = match access::entitled(d, user, &target.app).await {
            Ok(true) => give(d, (user, &db), &target, &server, &connection)
                .await
                .map(|_| ()),
            // A project left over from before the app was another's.
            Ok(false) => continue,
            Err(e) => Err(e),
        };
        if let Err(e) = given {
            log::warn!(
                "[app-toolchest] a project missed its new token: {}",
                scrub(&e)
            );
            // Where others keep theirs is not for everyone.
            if !held || user == caller {
                missed.push(target.repo_dir);
            }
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

/// Give `connection`, a new token that ended the ones before, to every project
/// of its app whose user may use it. One that misses it has to be connected
/// again. Called with [`CHANGING`] held.
pub(super) async fn hand_out(
    d: &Deploy,
    server: &McpServerConfig,
    connection: &AppConnection,
) -> Result<(), String> {
    // Also those with the address the app had before.
    let of_app = |t: &DeployTarget| {
        let same = t.toolchest_id.is_some() && t.toolchest_id.as_deref() == server.toolchest_id();
        t.git_url == connection.git_url || (same && t.app == connection.app)
    };
    for Sharing { user, db, target } in d.targets_that(of_app)? {
        let user = user.as_deref();
        let given = match access::entitled(d, user, &target.app).await {
            Ok(true) => give(d, (user, &db), &target, server, connection).await,
            Ok(false) => continue,
            Err(e) => Err(e),
        };
        if let Err(e) = given {
            log::warn!(
                "[app-toolchest] a project missed its new token: {}",
                scrub(&e)
            );
        }
    }
    Ok(())
}

/// Take the remote out of a project of `user`'s whose app isn't theirs any
/// more, so that it can have another. The project may be gone.
pub(super) async fn drop_remote(d: &Deploy, user: &str, target: &DeployTarget) {
    let done = match d.place_of(Some(user), None) {
        Ok(place) => credentials::remove_remote(&place, &target.repo_dir, &target.git_url).await,
        Err(e) => Err(e),
    };
    if let Err(e) = done {
        log::info!("[app-toolchest] a project kept its remote: {}", scrub(&e));
    }
}

/// Forget which app the session's project deploys to. The app stays, and so
/// does the project's code.
pub async fn forget(d: &Deploy, session_id: &str) -> Result<DeployChanged, String> {
    let _one = CHANGING.lock().await;
    let target = d.saved(session_id).await?;
    let standing = access::standing(d, &target.app).await?;
    if matches!(standing, Standing::SomeoneElses) {
        return Err(access::SOMEONE_ELSES.into());
    }
    untie(d, &target).await?;
    // Last, so that a server which is away doesn't keep the project tied.
    let revoked = match standing {
        Standing::Theirs => d.revoke_unused(&target.app, &target.git_url).await,
        Standing::NoAccess => Err(access::no_access(&target.app)),
        Standing::Unknown(e) => Err(e.to_string()),
        Standing::SomeoneElses => Ok(()),
    };
    let notice = revoked.err().map(|e| {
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

/// Take what the project of `target` has of App Toolchest away: its remote,
/// its settings, its credential and its row.
pub(super) async fn untie(d: &Deploy, target: &DeployTarget) -> Result<(), String> {
    let place = d.place(target.wsl_distro.as_deref())?;
    let (dir, url) = (&target.repo_dir, &target.git_url);
    credentials::remove_remote(&place, dir, url).await?;
    credentials::unconfigure(&place, dir, url).await?;
    credentials::remove(&place, &d.data_dir, &target.id).await?;
    d.scope()?.db.delete_deploy_target(&target.id)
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
