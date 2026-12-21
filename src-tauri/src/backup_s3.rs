//! A Back up job's S3 target from the window: Test connection (sign in, list
//! the folder and check it takes a file), the backups in the bucket, and
//! restoring one of them (`haruspex_services::backup::s3`). Requests go
//! through Settings → Network's proxy.

use haruspex_core::job_backup::{passphrase_key, S3Target};
use haruspex_services::backup::s3::{self, Probe};
use haruspex_services::backup::staged::{self, Summary};
use haruspex_services::proxy::network_proxy;
use tauri::{AppHandle, State};

use crate::db::InstanceDb;

/// The bucket a job's settings name. The secret key comes from the secret
/// `secret_key_ref` names, as the job reads it.
fn target(
    endpoint: String,
    region: Option<String>,
    bucket: String,
    prefix: String,
    access_key: String,
    secret_key_ref: Option<String>,
) -> Result<S3Target, String> {
    let endpoint = endpoint.trim().to_string();
    if !(endpoint.starts_with("https://") || endpoint.starts_with("http://")) {
        return Err("Set the Endpoint, starting https://.".into());
    }
    if bucket.trim().is_empty() || access_key.trim().is_empty() {
        return Err("Set the Bucket and Access key first.".into());
    }
    let reference = secret_key_ref
        .filter(|r| !r.is_empty())
        .ok_or("Type the Secret key first.")?;
    let key = passphrase_key(&reference).ok_or("The secret key setting is damaged.")?;
    let secret_key = haruspex_services::secrets::get_blocking(&key)?
        .ok_or("The secret key is gone. Type it again.")?;
    Ok(S3Target {
        endpoint,
        region: region
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| "us-east-1".into()),
        bucket: bucket.trim().to_string(),
        prefix: prefix.trim().to_string(),
        access_key: access_key.trim().to_string(),
        secret_key,
    })
}

/// Sign in to the bucket a job's settings name and say what is there.
#[tauri::command]
pub async fn backup_s3_probe(
    db: State<'_, InstanceDb>,
    endpoint: String,
    region: Option<String>,
    bucket: String,
    prefix: String,
    access_key: String,
    secret_key_ref: Option<String>,
) -> Result<Probe, String> {
    let target = target(endpoint, region, bucket, prefix, access_key, secret_key_ref)?;
    s3::probe(&target, network_proxy(&db).as_ref()).await
}

/// The job's backups in its bucket, newest first.
#[tauri::command]
pub async fn backup_s3_list(
    db: State<'_, InstanceDb>,
    endpoint: String,
    region: Option<String>,
    bucket: String,
    prefix: String,
    access_key: String,
    secret_key_ref: Option<String>,
) -> Result<Vec<Summary>, String> {
    let target = target(endpoint, region, bucket, prefix, access_key, secret_key_ref)?;
    s3::list(&target, network_proxy(&db).as_ref()).await
}

/// Download the job's backup `name` from its bucket, then stage it and
/// restart Haruspex to restore it, with its saved secrets when `passphrase`
/// opens them.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn backup_s3_restore_stage(
    app: AppHandle,
    db: State<'_, InstanceDb>,
    endpoint: String,
    region: Option<String>,
    bucket: String,
    prefix: String,
    access_key: String,
    secret_key_ref: Option<String>,
    name: String,
    passphrase: Option<String>,
) -> Result<(), String> {
    let target = target(endpoint, region, bucket, prefix, access_key, secret_key_ref)?;
    let data = crate::app_paths::data_dir(&app)?;
    let folder = staged::downloads(&data);
    let file = s3::fetch(&target, network_proxy(&db).as_ref(), &name, &folder).await?;
    let staged = tauri::async_runtime::spawn_blocking(move || {
        staged::stage(&data, &file, passphrase.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?;
    let summary = staged.inspect_err(|_| {
        // Nothing will restore it: it needn't take up room.
        let _ = std::fs::remove_dir_all(&folder);
    })?;
    log::info!("[restore] fetched and staged {}; restarting", summary.file);
    app.request_restart();
    Ok(())
}
