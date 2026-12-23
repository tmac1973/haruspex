//! Back up Haruspex: no model, one step. Writes an archive to the job's
//! target, its working folder or a folder on another machine over SFTP, and
//! keeps the newest few there. On the desktop, and on a
//! server with no users, that is the whole instance (what
//! `haruspex-server backup` writes); for a server user it is their own data
//! (what `export-user` writes). The archive comes from the host
//! (`job_backup`).
//!
//! The same pipeline as `src/lib/agent/jobs/types/backup/`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};

use crate::core::HaruspexCore;
use crate::job_backup::{
    BackupRequest, BackupTarget, DriveSignIn, DriveTarget, OwnRun, S3Target, SftpTarget,
    DRIVE_FOLDER,
};
use crate::jobs::pipelines::{PipelineContext, PipelineOutcome};

/// Backups kept when the job says nothing.
pub const DEFAULT_KEEP: u32 = 7;
/// The most backups a job keeps.
pub const MAX_KEEP: u32 = 100;

pub fn plan_step_prompts() -> Vec<String> {
    vec!["Back up".into()]
}

/// How many to keep, from the job's settings: [`DEFAULT_KEEP`] when unset,
/// held to 1..=[`MAX_KEEP`].
fn keep(cfg: &Value) -> u32 {
    cfg.get("keep")
        .and_then(Value::as_u64)
        .map(|n| n.clamp(1, MAX_KEEP as u64) as u32)
        .unwrap_or(DEFAULT_KEEP)
}

/// The folder the backup goes in: the job's working folder, which has to be
/// there already, outside Haruspex's own data, and, for a server user held
/// to some folders, inside one of them. Canonical.
fn backup_folder(core: &HaruspexCore, user_id: Option<&str>, raw: &str) -> Result<PathBuf, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("Pick a folder to save backups in (the job's working directory).".into());
    }
    if !Path::new(raw).is_absolute() {
        return Err(format!("{raw} isn't a full path."));
    }
    let folder = std::fs::canonicalize(raw).map_err(|e| format!("Can't use {raw}: {e}"))?;
    if !folder.is_dir() {
        return Err(format!("{raw} isn't a folder."));
    }
    let data = std::fs::canonicalize(&core.data_dir).unwrap_or_else(|_| core.data_dir.clone());
    if folder.starts_with(&data) {
        return Err(format!(
            "{raw} is inside Haruspex's own data folder. Pick a folder outside it."
        ));
    }
    if let Some(roots) = core.roots_for(user_id)? {
        if !crate::workspaces::inside(&folder, &roots) {
            return Err(format!(
                "{raw} is outside your folders. An admin can add one in Settings → Users."
            ));
        }
    }
    Ok(folder)
}

/// "412 MB", for the summary.
fn size(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let mb = bytes as f64 / MB;
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else if mb >= 10.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{mb:.1} MB")
    }
}

/// The secret a job setting names (`passphraseRef`, `keyPassphraseRef`).
/// `None` when it names none; an error when it names one that is gone, since
/// the user asked for it to be used. `what` says which, for the errors.
fn named_secret(
    core: &HaruspexCore,
    user_id: Option<&str>,
    reference: Option<&Value>,
    what: &str,
) -> Result<Option<String>, String> {
    let Some(reference) = reference.and_then(Value::as_str) else {
        return Ok(None);
    };
    if reference.is_empty() {
        return Ok(None);
    }
    let key = crate::job_backup::passphrase_key(reference).ok_or(format!(
        "The job's {what} setting is damaged. Set the {what} again."
    ))?;
    let key = crate::secrets::owned_key(user_id, &key)?;
    match core.secrets.get_secret(&key)? {
        Some(p) if !p.is_empty() => Ok(Some(p)),
        _ => Err(format!(
            "The job's {what} is gone. Set it again in the job's Back up section."
        )),
    }
}

/// The job's passphrase, from the secret its `passphraseRef` names.
fn passphrase(
    core: &HaruspexCore,
    user_id: Option<&str>,
    cfg: &Value,
) -> Result<Option<String>, String> {
    named_secret(core, user_id, cfg.get("passphraseRef"), "passphrase")
}

/// The SFTP server the job's `sftp` settings name. The key has to be a file
/// here, and, for a server user held to some folders, inside one of them.
fn sftp_target(
    core: &HaruspexCore,
    user_id: Option<&str>,
    cfg: &Value,
) -> Result<SftpTarget, String> {
    let sftp = cfg.get("sftp").cloned().unwrap_or(Value::Null);
    let text = |name: &str| {
        sftp.get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string()
    };
    let host = text("host");
    if host.is_empty() || host.contains(char::is_whitespace) {
        return Err("Set the SFTP server's Host in the job's Back up section.".into());
    }
    let port = match sftp.get("port").and_then(Value::as_u64) {
        None => 22,
        Some(p @ 1..=65535) => p as u16,
        Some(p) => return Err(format!("{p} isn't a port.")),
    };
    let user = text("user");
    if user.is_empty() {
        return Err("Set the SFTP User in the job's Back up section.".into());
    }
    let key = text("keyFile");
    if key.is_empty() {
        return Err("Pick the SSH Key file in the job's Back up section.".into());
    }
    if !Path::new(&key).is_absolute() {
        return Err(format!("{key} isn't a full path."));
    }
    let key_file = std::fs::canonicalize(&key).map_err(|e| format!("Can't use {key}: {e}"))?;
    if let Some(roots) = core.roots_for(user_id)? {
        if !crate::workspaces::inside(&key_file, &roots) {
            return Err(format!(
                "{key} is outside your folders. An admin can add one in Settings → Users."
            ));
        }
    }
    let host_key = Some(text("hostKey")).filter(|k| k.starts_with("SHA256:"));
    if host_key.is_none() {
        return Err(
            "Click Test connection in the job's Back up section, so the job knows the server."
                .into(),
        );
    }
    Ok(SftpTarget {
        host,
        port,
        user,
        dir: text("path"),
        key_file,
        key_passphrase: named_secret(
            core,
            user_id,
            sftp.get("keyPassphraseRef"),
            "key passphrase",
        )?,
        host_key,
    })
}

/// The bucket the job's `s3` settings name, with its secret key from the
/// secret `secretKeyRef` names.
fn s3_target(core: &HaruspexCore, user_id: Option<&str>, cfg: &Value) -> Result<S3Target, String> {
    let s3 = cfg.get("s3").cloned().unwrap_or(Value::Null);
    let text = |name: &str| {
        s3.get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string()
    };
    let endpoint = text("endpoint");
    let scheme_ok = endpoint.starts_with("https://") || endpoint.starts_with("http://");
    if !scheme_ok || endpoint.contains(char::is_whitespace) {
        return Err("Set the S3 Endpoint, starting https://, in the job's Back up section.".into());
    }
    let bucket = text("bucket");
    if bucket.is_empty() {
        return Err("Set the S3 Bucket in the job's Back up section.".into());
    }
    let access_key = text("accessKey");
    if access_key.is_empty() {
        return Err("Set the S3 Access key in the job's Back up section.".into());
    }
    let secret_key = named_secret(core, user_id, s3.get("secretKeyRef"), "secret key")?
        .ok_or("Set the S3 Secret key in the job's Back up section.")?;
    let region = Some(text("region"))
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| "us-east-1".into());
    Ok(S3Target {
        endpoint,
        region,
        bucket,
        prefix: text("prefix"),
        access_key,
        secret_key,
    })
}

/// The Google Drive folder the job's `drive` settings name, with the sign-in
/// from the secret `tokenRef` names.
fn drive_target(
    core: &HaruspexCore,
    user_id: Option<&str>,
    cfg: &Value,
) -> Result<DriveTarget, String> {
    let drive = cfg.get("drive").cloned().unwrap_or(Value::Null);
    let text = |name: &str| {
        drive
            .get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string()
    };
    let folder = Some(text("folder"))
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| DRIVE_FOLDER.into());
    if folder.contains(['/', '\\']) {
        return Err("A Drive folder is one name, with no / in it.".into());
    }
    let saved = named_secret(core, user_id, drive.get("tokenRef"), "Google sign-in")?
        .ok_or("Sign in to Google in the job's Back up section.")?;
    let sign_in: DriveSignIn = serde_json::from_str(&saved)
        .map_err(|_| "The job's Google sign-in is damaged. Sign in to Google again.")?;
    Ok(DriveTarget {
        folder,
        account: text("account"),
        client_id: sign_in.client_id,
        client_secret: sign_in.client_secret,
        refresh_token: sign_in.refresh_token,
    })
}

/// Where the job's backups go: its working folder, an SFTP server, an S3
/// bucket or a Google Drive folder.
fn target(
    core: &HaruspexCore,
    user_id: Option<&str>,
    cfg: &Value,
    working_dir: &str,
) -> Result<BackupTarget, String> {
    match cfg
        .get("target")
        .and_then(Value::as_str)
        .unwrap_or("folder")
    {
        "folder" => Ok(BackupTarget::Folder(backup_folder(
            core,
            user_id,
            working_dir,
        )?)),
        "sftp" => Ok(BackupTarget::Sftp(sftp_target(core, user_id, cfg)?)),
        "s3" => Ok(BackupTarget::S3(s3_target(core, user_id, cfg)?)),
        "drive" => Ok(BackupTarget::Drive(drive_target(core, user_id, cfg)?)),
        other => Err(format!(
            "This version of Haruspex can't back up to {other}. Update it, or pick another target."
        )),
    }
}

fn summary(
    file: &Path,
    place: Option<&str>,
    bytes: u64,
    removed: usize,
    trashed: bool,
    secrets: Option<usize>,
    encrypted: bool,
) -> String {
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| file.display().to_string());
    let mut out = match place {
        Some(place) => format!("Saved {name} ({}) to {place}.", size(bytes)),
        None => format!("Saved {name} ({}).", size(bytes)),
    };
    if encrypted {
        out.push_str(" Encrypted with the job's passphrase.");
    }
    match secrets {
        None => {}
        Some(1) => out.push_str(" 1 saved secret sealed in."),
        Some(n) => out.push_str(&format!(" {n} saved secrets sealed in.")),
    }
    match (removed, trashed) {
        (0, _) => {}
        (1, false) => out.push_str(" Removed 1 older backup."),
        (n, false) => out.push_str(&format!(" Removed {n} older backups.")),
        (1, true) => out.push_str(" Moved 1 older backup to the Drive trash."),
        (n, true) => out.push_str(&format!(" Moved {n} older backups to the Drive trash.")),
    }
    out
}

/// Whose data the job backs up: `None` for the whole instance, else server
/// user `user_id`'s own. Their job backs up theirs, unless its `what` is
/// `server`, which only an admin's may be: the whole server, as
/// `haruspex-server backup` makes it. The desktop and a server with no users
/// always back up the whole instance.
fn whose(
    core: &HaruspexCore,
    user_id: Option<&str>,
    cfg: &Value,
) -> Result<Option<String>, String> {
    let Some(id) = user_id else {
        return Ok(None);
    };
    if cfg.get("what").and_then(Value::as_str) != Some("server") {
        return Ok(Some(id.to_string()));
    }
    let user = core.db.get_user(id)?.ok_or("This user was removed.")?;
    if !user.admin {
        return Err(
            "Only an admin can back up the whole server. Set What to My data in the job's Back up \
             section."
                .into(),
        );
    }
    Ok(None)
}

/// Whether the job encrypts the whole archive (`encrypt`). It needs the
/// passphrase, so a job that asks without one fails rather than sending a
/// backup out in the clear.
fn encrypt(cfg: &Value, has_passphrase: bool) -> Result<bool, String> {
    let wanted = cfg.get("encrypt").and_then(Value::as_bool).unwrap_or(false);
    if wanted && !has_passphrase {
        return Err(
            "Encrypting the whole backup needs a passphrase. Set one in the job's Back up \
             section."
                .into(),
        );
    }
    Ok(wanted)
}

pub async fn run(ctx: &PipelineContext) -> Result<PipelineOutcome, String> {
    let cfg = ctx.type_config();
    // The job's own settings and secrets are its owner's, whatever it backs up.
    let owner = ctx.scope.user_id().map(String::from);
    let target = target(&ctx.core, owner.as_deref(), &cfg, &ctx.job.working_dir)?;
    let host = ctx.core.job_backup().ok_or("Backups can't be made here.")?;
    let user_id = whose(&ctx.core, owner.as_deref(), &cfg)?;
    let mut request = BackupRequest {
        target,
        with_models: user_id.is_none()
            && cfg
                .get("withModels")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        passphrase: passphrase(&ctx.core, owner.as_deref(), &cfg)?,
        encrypt: false,
        own_run: Some(OwnRun {
            owner: owner.clone(),
            run_id: ctx.run_id,
        }),
        user_id,
        keep: keep(&cfg),
    };
    request.encrypt = encrypt(&cfg, request.passphrase.is_some())?;

    ctx.check_cancelled()?;
    ctx.emit_progress("Writing the backup");
    // Cancelling the run sets `stop`, and the host stops writing.
    let stop = Arc::new(AtomicBool::new(false));
    let watch = {
        let (cancel, stop) = (ctx.cancel.clone(), stop.clone());
        tokio::spawn(async move {
            cancel.cancelled().await;
            stop.store(true, Ordering::Relaxed);
        })
    };
    // Drive's old backups go to its trash, not away.
    let trashed = matches!(request.target, BackupTarget::Drive(_));
    let encrypted = request.encrypt;
    let made = tokio::task::spawn_blocking(move || host.back_up(&request, stop)).await;
    watch.abort();
    ctx.check_cancelled()?;
    let done = made.map_err(|e| format!("The backup stopped: {e}"))??;

    let summary = summary(
        &done.file,
        done.place.as_deref(),
        done.bytes,
        done.removed.len(),
        trashed,
        done.secrets,
        encrypted,
    );
    Ok(PipelineOutcome {
        result: Some(json!({
            "file": done.file.display().to_string(),
            "place": done.place,
            "bytes": done.bytes,
            "removed": done.removed,
            "secrets": done.secrets,
            "summary": summary,
        })),
        fallback_step_output: Some(summary),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_must_be_a_full_path_to_one_outside_the_data() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        std::fs::create_dir_all(data.join("inside")).unwrap();
        std::fs::create_dir_all(tmp.path().join("out")).unwrap();
        let db = std::sync::Arc::new(crate::db::InstanceDb::open(&data.join("i.db")).unwrap());
        let core = HaruspexCore::new(crate::HaruspexCoreConfig::headless(db, data.join("models")));
        let folder = |raw: &str| backup_folder(&core, None, raw);

        assert!(folder("  ").unwrap_err().starts_with("Pick a folder"));
        assert!(folder("out").unwrap_err().contains("isn't a full path"));
        assert!(folder(&tmp.path().join("gone").to_string_lossy())
            .unwrap_err()
            .starts_with("Can't use"));
        assert!(folder(&data.join("inside").to_string_lossy())
            .unwrap_err()
            .contains("inside Haruspex's own data folder"));
        assert_eq!(
            folder(&tmp.path().join("out").to_string_lossy()).unwrap(),
            std::fs::canonicalize(tmp.path().join("out")).unwrap()
        );
    }

    #[test]
    fn the_passphrase_comes_from_the_secret_the_job_names() {
        let tmp = tempfile::tempdir().unwrap();
        let db =
            std::sync::Arc::new(crate::db::InstanceDb::open(&tmp.path().join("i.db")).unwrap());
        let mut cfg = crate::HaruspexCoreConfig::headless(db, tmp.path().join("models"));
        cfg.secrets = std::sync::Arc::new(
            crate::secrets::MemorySecretStore::new().with_secret("backup:ab12-cd", "horse"),
        );
        let core = HaruspexCore::new(cfg);
        assert_eq!(passphrase(&core, None, &json!({})).unwrap(), None);
        assert_eq!(
            passphrase(&core, None, &json!({ "passphraseRef": "" })).unwrap(),
            None
        );
        assert_eq!(
            passphrase(&core, None, &json!({ "passphraseRef": "ab12-cd" })).unwrap(),
            Some("horse".into())
        );
        assert!(passphrase(&core, None, &json!({ "passphraseRef": "gone" }))
            .unwrap_err()
            .contains("is gone"));
        assert!(passphrase(&core, None, &json!({ "passphraseRef": "../x" }))
            .unwrap_err()
            .contains("damaged"));
    }

    #[test]
    fn keep_defaults_and_stays_in_range() {
        assert_eq!(keep(&json!({})), DEFAULT_KEEP);
        assert_eq!(keep(&json!({ "keep": 0 })), 1);
        assert_eq!(keep(&json!({ "keep": 3 })), 3);
        assert_eq!(keep(&json!({ "keep": 5000 })), MAX_KEEP);
        assert_eq!(keep(&json!({ "keep": "3" })), DEFAULT_KEEP);
    }

    #[test]
    fn the_summary_names_the_file_its_size_and_what_went() {
        let file = Path::new("/b/haruspex-backup-20261220-030000.tar.gz");
        assert_eq!(
            summary(file, None, 3 * 1024 * 1024 / 2, 0, false, None, false),
            "Saved haruspex-backup-20261220-030000.tar.gz (1.5 MB)."
        );
        assert_eq!(
            summary(file, None, 412 * 1024 * 1024, 1, false, None, false),
            "Saved haruspex-backup-20261220-030000.tar.gz (412 MB). Removed 1 older backup."
        );
        assert_eq!(
            summary(file, None, 3 * 1024 * 1024 * 1024, 2, false, None, false),
            "Saved haruspex-backup-20261220-030000.tar.gz (3.0 GB). Removed 2 older backups."
        );
        assert_eq!(
            summary(file, None, 412 * 1024 * 1024, 0, false, Some(12), false),
            "Saved haruspex-backup-20261220-030000.tar.gz (412 MB). 12 saved secrets sealed in."
        );
        assert_eq!(
            summary(
                file,
                Some("tim@nas:22"),
                412 * 1024 * 1024,
                0,
                false,
                None,
                false
            ),
            "Saved haruspex-backup-20261220-030000.tar.gz (412 MB) to tim@nas:22."
        );
        assert_eq!(
            summary(
                file,
                Some("Haruspex backups in Google Drive"),
                412 * 1024 * 1024,
                2,
                true,
                None,
                false
            ),
            "Saved haruspex-backup-20261220-030000.tar.gz (412 MB) to Haruspex backups in Google \
             Drive. Moved 2 older backups to the Drive trash."
        );
        let sealed = Path::new("/b/haruspex-backup-20261220-030000.tar.gz.enc");
        assert_eq!(
            summary(sealed, None, 412 * 1024 * 1024, 0, false, Some(3), true),
            "Saved haruspex-backup-20261220-030000.tar.gz.enc (412 MB). Encrypted with the job's \
             passphrase. 3 saved secrets sealed in."
        );
    }

    #[test]
    fn encrypting_the_whole_backup_needs_its_passphrase() {
        assert!(!encrypt(&json!({}), false).unwrap());
        assert!(!encrypt(&json!({ "encrypt": false }), true).unwrap());
        assert!(encrypt(&json!({ "encrypt": true }), true).unwrap());
        assert!(encrypt(&json!({ "encrypt": true }), false)
            .unwrap_err()
            .contains("needs a passphrase"));
    }

    #[test]
    fn an_sftp_target_needs_a_host_user_key_and_a_trusted_host_key() {
        let tmp = tempfile::tempdir().unwrap();
        let db =
            std::sync::Arc::new(crate::db::InstanceDb::open(&tmp.path().join("i.db")).unwrap());
        let mut cfg = crate::HaruspexCoreConfig::headless(db, tmp.path().join("models"));
        cfg.secrets = std::sync::Arc::new(
            crate::secrets::MemorySecretStore::new().with_secret("backup:kk", "open sesame"),
        );
        let core = HaruspexCore::new(cfg);
        let key = tmp.path().join("id_ed25519");
        std::fs::write(&key, "key").unwrap();
        let key = key.to_string_lossy().into_owned();
        let sftp = |s: Value| target(&core, None, &json!({ "target": "sftp", "sftp": s }), "");

        let good = json!({
            "host": " nas.lan ", "user": "tim", "path": "backups/haruspex", "keyFile": key,
            "hostKey": "SHA256:abc", "keyPassphraseRef": "kk"
        });
        let BackupTarget::Sftp(t) = sftp(good.clone()).unwrap() else {
            panic!("not sftp")
        };
        assert_eq!(t.host, "nas.lan");
        assert_eq!(t.port, 22);
        assert_eq!(t.dir, "backups/haruspex");
        assert_eq!(t.key_passphrase.as_deref(), Some("open sesame"));
        assert_eq!(t.host_key.as_deref(), Some("SHA256:abc"));
        assert_eq!(t.place(), "tim@nas.lan:22");

        let with = |k: &str, v: Value| {
            let mut c = good.clone();
            c[k] = v;
            sftp(c).unwrap_err()
        };
        assert!(with("host", json!("")).contains("Host"));
        assert!(with("host", json!("a b")).contains("Host"));
        assert!(with("port", json!(70000)).contains("isn't a port"));
        assert!(with("user", json!("")).contains("User"));
        assert!(with("keyFile", json!("id_ed25519")).contains("isn't a full path"));
        let gone = tmp.path().join("gone");
        assert!(with("keyFile", json!(gone)).starts_with("Can't use"));
        assert!(with("hostKey", json!("")).contains("Test connection"));
        assert!(with("keyPassphraseRef", json!("gone")).contains("key passphrase is gone"));
        assert!(target(&core, None, &json!({ "target": "dropbox" }), "")
            .unwrap_err()
            .contains("can't back up to dropbox"));
    }

    #[test]
    fn only_an_admin_backs_up_the_whole_server() {
        let tmp = tempfile::tempdir().unwrap();
        let db =
            std::sync::Arc::new(crate::db::InstanceDb::open(&tmp.path().join("i.db")).unwrap());
        let admin = db.create_user("ada", "x", true, 0).unwrap();
        let user = db.create_user("bob", "x", false, 0).unwrap();
        let core = HaruspexCore::new(crate::HaruspexCoreConfig::headless(
            db,
            tmp.path().join("models"),
        ));
        let server = json!({ "what": "server" });
        let mine = json!({ "what": "mine" });
        assert_eq!(whose(&core, None, &server).unwrap(), None);
        assert_eq!(whose(&core, None, &json!({})).unwrap(), None);
        assert_eq!(whose(&core, Some(&admin.id), &server).unwrap(), None);
        assert_eq!(
            whose(&core, Some(&admin.id), &mine).unwrap().as_deref(),
            Some(admin.id.as_str())
        );
        assert_eq!(
            whose(&core, Some(&admin.id), &json!({}))
                .unwrap()
                .as_deref(),
            Some(admin.id.as_str())
        );
        assert!(whose(&core, Some(&user.id), &server)
            .unwrap_err()
            .contains("Only an admin"));
        assert_eq!(
            whose(&core, Some(&user.id), &mine).unwrap().as_deref(),
            Some(user.id.as_str())
        );
        assert!(whose(&core, Some("gone"), &server).is_err());
    }

    #[test]
    fn an_s3_target_needs_an_endpoint_bucket_and_both_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let db =
            std::sync::Arc::new(crate::db::InstanceDb::open(&tmp.path().join("i.db")).unwrap());
        let mut cfg = crate::HaruspexCoreConfig::headless(db, tmp.path().join("models"));
        cfg.secrets = std::sync::Arc::new(
            crate::secrets::MemorySecretStore::new().with_secret("backup:sk", "shh"),
        );
        let core = HaruspexCore::new(cfg);
        let s3 = |s: Value| target(&core, None, &json!({ "target": "s3", "s3": s }), "");
        let good = json!({
            "endpoint": " https://s3.example.com ", "bucket": "b", "prefix": "haruspex/",
            "accessKey": "AK", "secretKeyRef": "sk"
        });
        let BackupTarget::S3(t) = s3(good.clone()).unwrap() else {
            panic!("not s3")
        };
        assert_eq!(t.endpoint, "https://s3.example.com");
        assert_eq!(t.region, "us-east-1");
        assert_eq!(t.prefix, "haruspex/");
        assert_eq!(t.secret_key, "shh");
        assert_eq!(t.place(), "b/haruspex on s3.example.com");

        let with = |k: &str, v: Value| {
            let mut c = good.clone();
            c[k] = v;
            s3(c).unwrap_err()
        };
        assert!(with("endpoint", json!("")).contains("Endpoint"));
        assert!(with("endpoint", json!("s3.example.com")).contains("Endpoint"));
        assert!(with("bucket", json!("")).contains("Bucket"));
        assert!(with("accessKey", json!("")).contains("Access key"));
        assert!(with("secretKeyRef", json!("")).contains("Secret key"));
        assert!(with("secretKeyRef", json!("gone")).contains("secret key is gone"));
        let mut eu = good.clone();
        eu["region"] = json!("eu-west-1");
        let BackupTarget::S3(t) = s3(eu).unwrap() else {
            panic!("not s3")
        };
        assert_eq!(t.region, "eu-west-1");
    }

    #[test]
    fn a_drive_target_needs_a_sign_in() {
        let tmp = tempfile::tempdir().unwrap();
        let db =
            std::sync::Arc::new(crate::db::InstanceDb::open(&tmp.path().join("i.db")).unwrap());
        let mut cfg = crate::HaruspexCoreConfig::headless(db, tmp.path().join("models"));
        cfg.secrets = std::sync::Arc::new(
            crate::secrets::MemorySecretStore::new()
                .with_secret(
                    "backup:tok",
                    r#"{"clientId":"id","clientSecret":"shh","refreshToken":"rt"}"#,
                )
                .with_secret("backup:bad", "not json"),
        );
        let core = HaruspexCore::new(cfg);
        let drive = |d: Value| target(&core, None, &json!({ "target": "drive", "drive": d }), "");
        let BackupTarget::Drive(t) =
            drive(json!({ "tokenRef": "tok", "account": "me@example.com" })).unwrap()
        else {
            panic!("not drive")
        };
        assert_eq!(t.folder, DRIVE_FOLDER);
        assert_eq!(
            (
                t.client_id.as_str(),
                t.client_secret.as_str(),
                t.refresh_token.as_str()
            ),
            ("id", "shh", "rt")
        );
        assert_eq!(
            t.place(),
            "Haruspex backups in me@example.com's Google Drive"
        );
        let BackupTarget::Drive(t) =
            drive(json!({ "tokenRef": "tok", "folder": " Mine " })).unwrap()
        else {
            panic!("not drive")
        };
        assert_eq!(t.folder, "Mine");
        assert!(drive(json!({})).unwrap_err().contains("Sign in to Google"));
        assert!(drive(json!({ "tokenRef": "gone" }))
            .unwrap_err()
            .contains("Google sign-in is gone"));
        assert!(drive(json!({ "tokenRef": "bad" }))
            .unwrap_err()
            .contains("damaged"));
        assert!(drive(json!({ "tokenRef": "tok", "folder": "a/b" }))
            .unwrap_err()
            .contains("one name"));
    }
}
