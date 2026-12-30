//! A project that is there already and is to deploy: what is known of its
//! folder before anything is made, a git repository for one that has none,
//! and taking over the remote an earlier set-up left. An app for it is made
//! as any other is ([`super::provision`]). No file of the project changes.

use haruspex_core::db::types::CodeLocation;
use haruspex_core::db::DeployTarget;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::access::{self, Standing};
use super::client::AppToolchest;
use super::credentials;
use super::provision::plainly;
use super::publish::{self, DeployProblem};
use super::targets::{no_grant, renew, repo_dir, untie, Deploy, DeployChanged, CHANGING};
use crate::code::git::{self, Place, GIT_TIMEOUT};
use crate::code::project::{host_folder, INIT};
use crate::command_run::wsl::resolve_location;

const NO_REPOSITORY: &str = "This project has no git repository.";

/// A folder on this computer, or in a WSL distro.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DeployFolderArgs {
    pub folder: String,
    /// Windows: the WSL distro `folder` is in; none for This PC.
    #[ts(optional = nullable)]
    pub wsl_distro: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DeployAdoptArgs {
    pub folder: String,
    #[ts(optional = nullable)]
    pub wsl_distro: Option<String>,
    /// The project's branch that deploys.
    pub branch: String,
}

/// A remote named `toolchest` that Haruspex didn't make.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct DeployRemote {
    /// The connected server's app it goes to; none when it goes elsewhere.
    pub app: Option<String>,
}

/// What deploying a folder starts from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DeployFolder {
    /// It is in a git repository.
    pub repository: bool,
    /// The app it deploys to already.
    pub target: Option<DeployTarget>,
    pub remote: Option<DeployRemote>,
    /// The branch checked out.
    pub branch: Option<String>,
    /// The repository's main line, when it has one by a usual name.
    pub default_branch: Option<String>,
    pub branches: Vec<String>,
}

/// Where a folder is, checked.
pub(super) async fn locate(
    d: &Deploy,
    folder: &str,
    wsl_distro: Option<&str>,
) -> Result<(Place, CodeLocation), String> {
    let mut at = resolve_location(wsl_distro, folder).await?;
    let place = d.place(at.wsl_distro.as_deref())?;
    if !place.available().await {
        return Err("Git isn't installed, and deploying to App Toolchest needs it.".into());
    }
    if !matches!(place, Place::Wsl(_)) {
        at.root = host_folder(&at.root)?;
    }
    Ok((place, at))
}

pub async fn look(d: &Deploy, args: &DeployFolderArgs) -> Result<DeployFolder, String> {
    access::may_deploy(d)?;
    let (place, at) = locate(d, &args.folder, args.wsl_distro.as_deref()).await?;
    let Some(status) = git::status_in(&place, &at.root).await? else {
        return Ok(DeployFolder {
            repository: false,
            target: None,
            remote: None,
            branch: None,
            default_branch: None,
            branches: Vec::new(),
        });
    };
    let target = d.target_at(&at).await?;
    let mut remote = match target {
        Some(_) => None,
        None => credentials::remote_url(&place, &at.root).await?,
    }
    .map(|url| DeployRemote {
        app: app_at(d, &url),
    });
    if let Some(app) = remote.as_mut().and_then(|r| r.app.take()) {
        // Whether there is an app they may not use isn't said.
        if !matches!(access::standing(d, &app).await?, Standing::SomeoneElses) {
            remote = Some(DeployRemote { app: Some(app) });
        }
    }
    Ok(DeployFolder {
        repository: true,
        target: match target {
            Some(t) => match access::standing(d, &t.app).await? {
                // Deploying the project again clears what is left of it.
                Standing::SomeoneElses => None,
                _ => Some(t),
            },
            None => None,
        },
        remote,
        branch: status.branch,
        default_branch: status.default_branch,
        branches: git::branches_in(&place, &at.root).await?,
    })
}

/// Make `folder` a git repository, with nothing committed.
pub async fn create_repository(d: &Deploy, args: &DeployFolderArgs) -> Result<(), String> {
    access::may_deploy(d)?;
    let (place, at) = locate(d, &args.folder, args.wsl_distro.as_deref()).await?;
    if repo_dir(&place, &at.root).await?.is_some() {
        return Ok(());
    }
    git::run_ok(&place, &at.root, INIT, GIT_TIMEOUT, true)
        .await
        .map(|_| ())
}

/// The connected server's app whose repository `url` is.
fn app_at(d: &Deploy, url: &str) -> Option<String> {
    let connection = super::saved_connection(d.scopes.instance())?;
    let server = url::Url::parse(connection.remote_url()?).ok()?;
    let url = url::Url::parse(url).ok()?;
    if url.origin() != server.origin() {
        return None;
    }
    let app = url.path().strip_prefix("/git/")?;
    let app = app.trim_end_matches('/');
    let app = app.strip_suffix(".git").unwrap_or(app);
    let named = |c: char| c.is_ascii_alphanumeric() || c == '-';
    (!app.is_empty() && app.chars().all(named)).then(|| app.to_string())
}

/// The branch of the repository at `root` that will deploy: `asked`, which
/// must be there, or the one checked out.
pub(super) async fn branch(
    place: &Place,
    root: &str,
    asked: Option<&str>,
) -> Result<Option<String>, String> {
    let now = git::status_in(place, root).await?.and_then(|s| s.branch);
    let Some(asked) = asked else {
        return Ok(now);
    };
    // Before the first commit there is a branch and no ref for it.
    if now.as_deref() != Some(asked) {
        let all = git::branches_in(place, root).await?;
        if !all.iter().any(|b| b == asked) {
            return Err(format!("This project has no branch '{asked}'."));
        }
    }
    Ok(Some(asked.to_string()))
}

/// That the project at `at` deploys to no app yet. What is left of one that
/// is no longer the caller's is taken away. Called with [`CHANGING`] held.
pub(super) async fn no_target(d: &Deploy, at: &CodeLocation) -> Result<(), String> {
    let Some(target) = d.target_at(at).await? else {
        return Ok(());
    };
    match access::standing(d, &target.app).await? {
        Standing::SomeoneElses => untie(d, &target).await,
        _ => Err(format!("This project already deploys to {}.", target.app)),
    }
}

/// That a remote stands in the way, said before anything is made.
pub(super) async fn no_remote(place: &Place, root: &str) -> Result<(), String> {
    match credentials::remote_url(place, root).await? {
        Some(_) => Err(credentials::REMOTE_TAKEN.into()),
        None => Ok(()),
    }
}

/// Deploy to the app the project's own `toolchest` remote goes to. Its
/// address loses the token it may have, and Haruspex gets one of its own.
pub async fn adopt(d: &Deploy, args: &DeployAdoptArgs) -> Result<DeployChanged, String> {
    access::may_deploy(d)?;
    let _one = CHANGING.lock().await;
    let (place, at) = locate(d, &args.folder, args.wsl_distro.as_deref()).await?;
    let dir = repo_dir(&place, &at.root).await?.ok_or(NO_REPOSITORY)?;
    no_target(d, &at).await?;
    let url = credentials::remote_url(&place, &at.root)
        .await?
        .ok_or("This project has no App Toolchest remote any more.")?;
    credentials::hide_url(&url);
    let app = app_at(d, &url).ok_or(credentials::REMOTE_TAKEN)?;
    access::may_use(d, &app).await?;
    let branch = branch(&place, &at.root, Some(&args.branch)).await?;

    // Before anything changes: whether the app is there for this connection.
    let server_id = d.server()?;
    let server = AppToolchest::new(&d.mcp, &server_id);
    let status = match server.app_status(&app).await {
        Ok(status) => status,
        Err(e) => {
            let said = credentials::scrub(&plainly(e.clone()));
            let (problem, _) = publish::why(&server, &app, e).await;
            return Err(match problem {
                DeployProblem::NoGrant => no_grant(&app),
                _ => said,
            });
        }
    };
    let target = DeployTarget {
        id: uuid::Uuid::new_v4().to_string(),
        repo_dir: dir,
        wsl_distro: at.wsl_distro,
        server_id,
        template: status.template.unwrap_or_default(),
        git_url: credentials::without_user(&url),
        preview_url: status.preview_url,
        live_url: status.live_url,
        branch: branch.unwrap_or(args.branch.clone()),
        created_at: chrono::Utc::now().to_rfc3339(),
        toolchest_id: d.connection()?.toolchest_id().map(str::to_string),
        app,
    };
    let done = renew(d, &target).await;
    if done.is_err() {
        // It isn't remembered, so neither is its credential.
        if let Err(e) = credentials::remove(&place, &d.data_dir, &target.id).await {
            log::warn!("[app-toolchest] {e}");
        }
    }
    done
}
