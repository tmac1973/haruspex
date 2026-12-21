//! A Back up job's Google Drive target from the window: signing in, Test
//! connection (reach the folder and check it takes a file), the backups in
//! the folder, and restoring one of them (`haruspex_services::backup::drive`).
//! Requests go through Settings → Network's proxy.

use haruspex_core::job_backup::{passphrase_key, DriveSignIn, DriveTarget, DRIVE_FOLDER};
use haruspex_services::backup::drive::{self, DriveAccount, Probe};
use haruspex_services::backup::staged::{self, Summary};
use haruspex_services::mcp::oauth;
use haruspex_services::proxy::network_proxy;
use tauri::{AppHandle, State};

use crate::db::InstanceDb;

/// The secret a job's `tokenRef` names.
fn token_key(token_ref: &str) -> Result<String, String> {
    passphrase_key(token_ref).ok_or_else(|| "The Google sign-in setting is damaged.".into())
}

/// The Drive folder a job's settings name, signed in as the secret
/// `token_ref` names keeps.
fn target(
    folder: Option<String>,
    account: Option<String>,
    token_ref: Option<String>,
) -> Result<DriveTarget, String> {
    let folder = folder
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| DRIVE_FOLDER.into());
    if folder.contains(['/', '\\']) {
        return Err("A Drive folder is one name, with no / in it.".into());
    }
    let reference = token_ref
        .filter(|r| !r.is_empty())
        .ok_or("Sign in to Google first.")?;
    let saved = haruspex_services::secrets::get_blocking(&token_key(&reference)?)?
        .ok_or("The Google sign-in is gone. Sign in to Google again.")?;
    let sign_in: DriveSignIn = serde_json::from_str(&saved)
        .map_err(|_| "The Google sign-in is damaged. Sign in to Google again.")?;
    Ok(DriveTarget {
        folder,
        account: account.unwrap_or_default(),
        client_id: sign_in.client_id,
        client_secret: sign_in.client_secret,
        refresh_token: sign_in.refresh_token,
    })
}

/// Sign in to Google in the browser for a Back up job, and keep the sign-in
/// under `token_ref`. The client is the Google Workspace card's own app
/// when `from_server` names its sign-in, else `client_id` and
/// `client_secret` from a client file.
#[tauri::command]
pub async fn backup_drive_sign_in(
    db: State<'_, InstanceDb>,
    token_ref: String,
    client_id: Option<String>,
    client_secret: Option<String>,
    from_server: Option<String>,
) -> Result<DriveAccount, String> {
    let key = token_key(&token_ref)?;
    let (client_id, client_secret) = match from_server.filter(|s| !s.is_empty()) {
        Some(id) => {
            let app = oauth::load_client(oauth::Whose::instance(&id))
                .await?
                .filter(|c| c.source == oauth::ClientSource::User)
                .ok_or(
                    "The Google Workspace card has no client of its own. Choose a client file.",
                )?;
            (app.client_id, app.client_secret.unwrap_or_default())
        }
        None => (
            client_id.unwrap_or_default(),
            client_secret.unwrap_or_default(),
        ),
    };
    let signed = drive::sign_in(
        &token_ref,
        &client_id,
        &client_secret,
        network_proxy(&db).as_ref(),
    )
    .await?;
    let saved = serde_json::to_string(&DriveSignIn {
        client_id: client_id.trim().to_string(),
        client_secret: client_secret.trim().to_string(),
        refresh_token: signed.refresh_token,
    })
    .map_err(|e| e.to_string())?;
    haruspex_services::secrets::set(&key, &saved).await?;
    Ok(DriveAccount {
        account: signed.account,
    })
}

/// Stop the sign-in for `token_ref` that is waiting for the browser.
#[tauri::command]
pub fn backup_drive_sign_in_cancel(token_ref: String) {
    drive::cancel_sign_in(&token_ref);
}

/// Reach the Drive folder a job's settings name, making it when it isn't
/// there, and say what is in it.
#[tauri::command]
pub async fn backup_drive_probe(
    db: State<'_, InstanceDb>,
    folder: Option<String>,
    account: Option<String>,
    token_ref: Option<String>,
) -> Result<Probe, String> {
    let target = target(folder, account, token_ref)?;
    drive::probe(&target, network_proxy(&db).as_ref()).await
}

/// The job's backups in its Drive folder, newest first.
#[tauri::command]
pub async fn backup_drive_list(
    db: State<'_, InstanceDb>,
    folder: Option<String>,
    account: Option<String>,
    token_ref: Option<String>,
) -> Result<Vec<Summary>, String> {
    let target = target(folder, account, token_ref)?;
    drive::list(&target, network_proxy(&db).as_ref()).await
}

/// Download the job's backup `name` from its Drive folder, then stage it and
/// restart Haruspex to restore it, with its saved secrets when `passphrase`
/// opens them.
#[tauri::command]
pub async fn backup_drive_restore_stage(
    app: AppHandle,
    db: State<'_, InstanceDb>,
    folder: Option<String>,
    account: Option<String>,
    token_ref: Option<String>,
    name: String,
    passphrase: Option<String>,
) -> Result<(), String> {
    let target = target(folder, account, token_ref)?;
    let data = crate::app_paths::data_dir(&app)?;
    let downloads = staged::downloads(&data);
    let file = drive::fetch(&target, network_proxy(&db).as_ref(), &name, &downloads).await?;
    let staged = tauri::async_runtime::spawn_blocking(move || {
        staged::stage(&data, &file, passphrase.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?;
    let summary = staged.inspect_err(|_| {
        // Nothing will restore it: it needn't take up room.
        let _ = std::fs::remove_dir_all(&downloads);
    })?;
    log::info!("[restore] fetched and staged {}; restarting", summary.file);
    app.request_restart();
    Ok(())
}
