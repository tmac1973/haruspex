//! The App Toolchest app a project deploys to, for the window
//! (`haruspex_services::app_toolchest`).

use haruspex_core::db::DeployTarget;
use haruspex_core::scope::UserScopes;
use haruspex_services::app_toolchest::apps::{self, DeployApps};
use haruspex_services::app_toolchest::existing::{
    self, DeployAdoptArgs, DeployFolder, DeployFolderArgs,
};
use haruspex_services::app_toolchest::provision::{
    self, DeployProvisionArgs, DeployProvisioned, DeployTemplate,
};
use haruspex_services::app_toolchest::publish::{
    self, DeployPublishArgs, DeployPublished, DeployState,
};
use haruspex_services::app_toolchest::targets::{self, Deploy, DeployChanged};
use haruspex_services::app_toolchest::upload::{self, DeployChanges, DeployPushArgs, DeployPushed};
use haruspex_services::mcp::McpSupervisor;
use tauri::{AppHandle, Manager};

fn deploy(app: &AppHandle) -> Result<Deploy, String> {
    Ok(Deploy {
        scopes: app.state::<UserScopes>().inner().clone(),
        mcp: app.state::<McpSupervisor>().inner().clone(),
        data_dir: crate::app_paths::data_dir(app)?,
        user: None,
        folders: Default::default(),
    })
}

/// The app the session's project deploys to.
#[tauri::command]
pub async fn deploy_target_get(
    app: AppHandle,
    session_id: String,
) -> Result<Option<DeployTarget>, String> {
    targets::get(&deploy(&app)?, &session_id).await
}

/// The kinds of app the connected App Toolchest can make.
#[tauri::command]
pub async fn deploy_templates(app: AppHandle) -> Result<Vec<DeployTemplate>, String> {
    provision::templates(&deploy(&app)?).await
}

/// The apps that can be opened as a new project.
#[tauri::command]
pub async fn deploy_apps(app: AppHandle) -> Result<DeployApps, String> {
    apps::mine(&deploy(&app)?).await
}

/// What deploying the project in `folder` starts from.
#[tauri::command]
pub async fn deploy_folder(
    app: AppHandle,
    folder: String,
    wsl_distro: Option<String>,
) -> Result<DeployFolder, String> {
    existing::look(&deploy(&app)?, &DeployFolderArgs { folder, wsl_distro }).await
}

/// Make `folder` a git repository. Nothing is committed.
#[tauri::command]
pub async fn deploy_repository_create(
    app: AppHandle,
    folder: String,
    wsl_distro: Option<String>,
) -> Result<(), String> {
    let args = DeployFolderArgs { folder, wsl_distro };
    existing::create_repository(&deploy(&app)?, &args).await
}

/// Deploy to the app the project's own `toolchest` remote goes to.
#[tauri::command]
pub async fn deploy_adopt(
    app: AppHandle,
    folder: String,
    wsl_distro: Option<String>,
    branch: String,
) -> Result<DeployChanged, String> {
    let args = DeployAdoptArgs {
        folder,
        wsl_distro,
        branch,
    };
    existing::adopt(&deploy(&app)?, &args).await
}

/// Make an app for a project. Answers once it is done, failed or stopped;
/// `deployProgress` events say how far it is.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn deploy_provision_start(
    host: AppHandle,
    id: String,
    app: String,
    template: String,
    folder: String,
    wsl_distro: Option<String>,
    name: Option<String>,
    branch: Option<String>,
    open: Option<bool>,
) -> Result<DeployProvisioned, String> {
    let args = DeployProvisionArgs {
        id,
        app,
        template,
        folder,
        wsl_distro,
        name,
        branch,
        open,
    };
    provision::start(&deploy(&host)?, args).await
}

/// Go on after the last finished step.
#[tauri::command]
pub async fn deploy_provision_retry(
    app: AppHandle,
    id: String,
) -> Result<DeployProvisioned, String> {
    provision::retry(&deploy(&app)?, &id).await
}

/// Stop a running one, or give up one that failed.
#[tauri::command]
pub async fn deploy_provision_cancel(app: AppHandle, id: String) -> Result<(), String> {
    provision::cancel(&deploy(&app)?, &id).await
}

/// The session's app and how it stands: its commits, and work not in them.
#[tauri::command]
pub async fn deploy_state(
    app: AppHandle,
    session_id: String,
) -> Result<Option<DeployState>, String> {
    publish::state(&deploy(&app)?, &session_id).await
}

/// Put exactly `commit` live. Answers once that is done, failed or stopped;
/// `deployPublishing` events say how far it is.
#[tauri::command]
pub async fn deploy_publish(
    app: AppHandle,
    id: String,
    session_id: String,
    commit: String,
) -> Result<DeployPublished, String> {
    let args = DeployPublishArgs {
        id,
        session_id,
        commit,
    };
    publish::publish(&deploy(&app)?, args).await
}

/// Stop publishing. The live site stays as it is.
#[tauri::command]
pub async fn deploy_publish_cancel(app: AppHandle, id: String) -> Result<(), String> {
    publish::cancel(&deploy(&app)?, &id)
}

/// The files the session's project has changed since its last commit.
#[tauri::command]
pub async fn deploy_changes(app: AppHandle, session_id: String) -> Result<DeployChanges, String> {
    upload::changes(&deploy(&app)?, &session_id).await
}

/// Commit the session's project and push it to its app's preview. Answers
/// once the preview has it, or with what the user is to be asked first.
#[tauri::command]
pub async fn deploy_push(
    app: AppHandle,
    session_id: String,
    message: Option<String>,
    files: Option<Vec<String>>,
    agreed: Option<String>,
) -> Result<DeployPushed, String> {
    let args = DeployPushArgs {
        session_id,
        message,
        files,
        agreed,
    };
    upload::push(&deploy(&app)?, args).await
}

/// New git access for the session's project; the old token is revoked.
#[tauri::command]
pub async fn deploy_reconnect(app: AppHandle, session_id: String) -> Result<DeployChanged, String> {
    targets::reconnect(&deploy(&app)?, &session_id).await
}

/// Forget the session's app. The app and the code stay.
#[tauri::command]
pub async fn deploy_target_forget(
    app: AppHandle,
    session_id: String,
) -> Result<DeployChanged, String> {
    targets::forget(&deploy(&app)?, &session_id).await
}
