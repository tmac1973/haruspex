//! A Back up job's SFTP target from the window: Test connection (sign in,
//! check the folder takes a file, and show the server's host key for the
//! job to trust), the backups on the server, and restoring one of them
//! (`haruspex_services::backup::sftp`).

use std::path::PathBuf;

use haruspex_core::job_backup::{passphrase_key, SftpTarget};
use haruspex_services::backup::sftp::{self, Probe};
use haruspex_services::backup::staged::{self, Summary};
use tauri::AppHandle;

/// The server a job's settings name. The key's passphrase comes from the
/// secret `key_passphrase_ref` names, as the job reads it.
fn target(
    host: String,
    port: Option<u16>,
    user: String,
    path: String,
    key_file: String,
    key_passphrase_ref: Option<String>,
    host_key: Option<String>,
) -> Result<SftpTarget, String> {
    let host = host.trim().to_string();
    if host.is_empty() || user.trim().is_empty() || key_file.trim().is_empty() {
        return Err("Set the Host, User and Key file first.".into());
    }
    let key_passphrase = match key_passphrase_ref.as_deref().filter(|r| !r.is_empty()) {
        None => None,
        Some(reference) => {
            let key = passphrase_key(reference).ok_or("The key passphrase setting is damaged.")?;
            Some(
                haruspex_services::secrets::get_blocking(&key)?
                    .ok_or("The key passphrase is gone. Type it again.")?,
            )
        }
    };
    Ok(SftpTarget {
        host,
        port: port.unwrap_or(22),
        user: user.trim().to_string(),
        dir: path.trim().to_string(),
        key_file: PathBuf::from(key_file.trim()),
        key_passphrase,
        host_key: host_key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty()),
    })
}

/// Connect to the SFTP server a job's settings name, whatever its host key,
/// and say what it found.
#[tauri::command]
pub async fn backup_sftp_probe(
    host: String,
    port: Option<u16>,
    user: String,
    path: String,
    key_file: String,
    key_passphrase_ref: Option<String>,
) -> Result<Probe, String> {
    let target = target(host, port, user, path, key_file, key_passphrase_ref, None)?;
    sftp::probe(&target).await
}

/// The job's backups on its SFTP server, newest first. Only a server showing
/// the host key the job trusts.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn backup_sftp_list(
    host: String,
    port: Option<u16>,
    user: String,
    path: String,
    key_file: String,
    key_passphrase_ref: Option<String>,
    host_key: String,
) -> Result<Vec<Summary>, String> {
    let target = target(
        host,
        port,
        user,
        path,
        key_file,
        key_passphrase_ref,
        Some(host_key),
    )?;
    sftp::list(&target).await
}

/// Download the job's backup `name` from its SFTP server, then stage it and
/// restart Haruspex to restore it, with its saved secrets when `passphrase`
/// opens them.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn backup_sftp_restore_stage(
    app: AppHandle,
    host: String,
    port: Option<u16>,
    user: String,
    path: String,
    key_file: String,
    key_passphrase_ref: Option<String>,
    host_key: String,
    name: String,
    passphrase: Option<String>,
) -> Result<(), String> {
    let target = target(
        host,
        port,
        user,
        path,
        key_file,
        key_passphrase_ref,
        Some(host_key),
    )?;
    let data = crate::app_paths::data_dir(&app)?;
    let file = sftp::fetch(&target, &name, &staged::downloads(&data)).await?;
    let staged = tauri::async_runtime::spawn_blocking(move || {
        staged::stage(&data, &file, passphrase.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?;
    let summary = match staged {
        Ok(summary) => summary,
        Err(e) => {
            // Nothing will restore it: it needn't take up room.
            if let Ok(data) = crate::app_paths::data_dir(&app) {
                let _ = std::fs::remove_dir_all(staged::downloads(&data));
            }
            return Err(e);
        }
    };
    log::info!("[restore] fetched and staged {}; restarting", summary.file);
    app.request_restart();
    Ok(())
}
