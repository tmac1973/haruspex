//! What the backup job asks of its host: write an archive of the instance,
//! or of one server user's data, into a folder, and keep only the newest
//! few there. The host makes the archive (`haruspex_services::backup::job`);
//! a core with no host for it can't run the job.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

/// One backup the job wants made.
#[derive(Clone, Debug, PartialEq)]
pub struct BackupRequest {
    /// Where the archive goes.
    pub target: BackupTarget,
    /// Whose data: a server user's id, or `None` for the whole instance.
    pub user_id: Option<String>,
    /// How many backups to keep at the target, the new one included. Older
    /// ones the job named are removed; nothing else there is.
    pub keep: u32,
    /// Put the downloaded models in too (whole-instance backups only).
    pub with_models: bool,
    /// Seal the saved secrets in with this; `None` leaves them out.
    pub passphrase: Option<String>,
    /// Encrypt the whole archive with the passphrase before it leaves the
    /// machine (`.tar.gz.enc`). Only with a passphrase.
    pub encrypt: bool,
    /// The run making the backup, which the copy of its owner's database
    /// still shows as running: the copy marks it finished, so a restore
    /// doesn't call it interrupted (see [`crate::db::settle_copied_run`]).
    pub own_run: Option<OwnRun>,
}

/// A run in the database of its owner: a server user's id, or `None` for the
/// instance's own.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnRun {
    pub owner: Option<String>,
    pub run_id: i64,
}

/// Where a backup goes.
#[derive(Clone, Debug, PartialEq)]
pub enum BackupTarget {
    /// A folder here, canonical and checked.
    Folder(PathBuf),
    /// A folder on another machine, over SFTP.
    Sftp(SftpTarget),
    /// A bucket in S3-compatible object storage.
    S3(S3Target),
    /// A folder in the user's Google Drive.
    Drive(DriveTarget),
}

/// The Drive folder backups go in when the job names none.
pub const DRIVE_FOLDER: &str = "Haruspex backups";

/// A folder in someone's Google Drive, reached with a sign-in that sees only
/// the files Haruspex made (`drive.file`), through the user's own Google
/// Cloud client.
#[derive(Clone, PartialEq)]
pub struct DriveTarget {
    /// The folder's name, at the top of My Drive. Haruspex makes it.
    pub folder: String,
    /// The Google account signed in, for messages; may be empty.
    pub account: String,
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
}

impl std::fmt::Debug for DriveTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DriveTarget")
            .field("folder", &self.folder)
            .field("account", &self.account)
            .field("client_id", &self.client_id)
            .field("client_secret", &"…")
            .field("refresh_token", &"…")
            .finish()
    }
}

impl DriveTarget {
    /// `folder in account's Google Drive`, for messages.
    pub fn place(&self) -> String {
        if self.account.is_empty() {
            format!("{} in Google Drive", self.folder)
        } else {
            format!("{} in {}'s Google Drive", self.folder, self.account)
        }
    }
}

/// A Drive sign-in as the secret a job's `drive.tokenRef` names keeps it:
/// the client it was made with and its refresh token.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveSignIn {
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
}

/// A bucket in S3-compatible object storage, reached with an access key.
#[derive(Clone, PartialEq)]
pub struct S3Target {
    /// The service's address, `https://…`. For AWS, `https://s3.<region>.amazonaws.com`.
    pub endpoint: String,
    /// The region requests are signed for. Most other services take any.
    pub region: String,
    pub bucket: String,
    /// What each backup's key starts with, such as `haruspex/`; may be empty.
    pub prefix: String,
    pub access_key: String,
    pub secret_key: String,
}

impl std::fmt::Debug for S3Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Target")
            .field("endpoint", &self.endpoint)
            .field("region", &self.region)
            .field("bucket", &self.bucket)
            .field("prefix", &self.prefix)
            .field("access_key", &self.access_key)
            .field("secret_key", &"…")
            .finish()
    }
}

impl S3Target {
    /// `bucket/prefix on host`, for messages.
    pub fn place(&self) -> String {
        let host = self
            .endpoint
            .split("://")
            .nth(1)
            .unwrap_or(&self.endpoint)
            .trim_end_matches('/');
        let prefix = self.prefix.trim().trim_matches('/');
        if prefix.is_empty() {
            format!("{} on {host}", self.bucket)
        } else {
            format!("{}/{prefix} on {host}", self.bucket)
        }
    }
}

/// A folder on another machine, reached over SFTP with a key.
#[derive(Clone, PartialEq)]
pub struct SftpTarget {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// The folder on the server. A relative one starts in the user's home.
    pub dir: String,
    /// The private key, a file here.
    pub key_file: PathBuf,
    /// Opens the key, when it has a passphrase.
    pub key_passphrase: Option<String>,
    /// The server's host key fingerprint (`SHA256:…`) the job trusts. A
    /// server showing any other is refused. `None` before Test connection
    /// has seen one: the backup is refused then too.
    pub host_key: Option<String>,
}

impl std::fmt::Debug for SftpTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SftpTarget")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("dir", &self.dir)
            .field("key_file", &self.key_file)
            .field("key_passphrase", &self.key_passphrase.as_ref().map(|_| "…"))
            .field("host_key", &self.host_key)
            .finish()
    }
}

impl SftpTarget {
    /// `user@host:port`, for messages.
    pub fn place(&self) -> String {
        format!("{}@{}:{}", self.user, self.host, self.port)
    }
}

/// The secret a backup job's passphrase is kept under, before
/// `secrets::owned_key` puts it under its server user: `backup:<ref>`, the
/// `passphraseRef` in the job's settings.
pub fn passphrase_key(reference: &str) -> Option<String> {
    let ok = !reference.is_empty()
        && reference.len() <= 64
        && reference
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    ok.then(|| format!("backup:{reference}"))
}

/// The secrets a job keeps, before `secrets::owned_key` puts them under its
/// server user: a Back up job's passphrase, its SFTP key's passphrase, its
/// S3 secret key and its Google Drive sign-in.
/// None for any other job.
pub fn job_secrets(job_type: &str, type_config: Option<&str>) -> Vec<String> {
    if job_type != "backup" {
        return Vec::new();
    }
    let Some(cfg) = type_config.and_then(|c| serde_json::from_str::<serde_json::Value>(c).ok())
    else {
        return Vec::new();
    };
    let reference =
        |v: Option<&serde_json::Value>| v.and_then(|v| v.as_str()).and_then(passphrase_key);
    [
        reference(cfg.get("passphraseRef")),
        reference(cfg.pointer("/sftp/keyPassphraseRef")),
        reference(cfg.pointer("/s3/secretKeyRef")),
        reference(cfg.pointer("/drive/tokenRef")),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Delete job `id` from `db`, then the secrets it keeps ([`job_secrets`])
/// for server user `user`. The job goes even when a secret can't; that is
/// logged.
pub fn delete_job(
    db: &crate::db::UserDb,
    secrets: &dyn crate::secrets::SecretStore,
    user: Option<&str>,
    id: i64,
) -> Result<(), String> {
    let kept = db
        .get_job(id)
        .map(|job| job_secrets(&job.job_type, job.type_config.as_deref()))
        .unwrap_or_default();
    db.delete_job(id)?;
    for key in kept {
        let gone = crate::secrets::owned_key(user, &key).and_then(|k| secrets.delete_secret(&k));
        if let Err(e) = gone {
            log::warn!("[jobs] job {id}'s passphrase wasn't deleted: {e}");
        }
    }
    Ok(())
}

/// What a backup made and removed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BackupDone {
    /// The backup, as a path at its target.
    pub file: PathBuf,
    /// Where the target is, for a target on another machine
    /// (`user@host:port`); `None` for a folder here.
    pub place: Option<String>,
    pub bytes: u64,
    /// How many saved secrets went in, sealed; `None` when none did.
    pub secrets: Option<usize>,
    /// The older backups removed to keep `keep`, by file name.
    pub removed: Vec<String>,
}

/// Makes backups. Blocking: the job calls it off the async threads.
pub trait JobBackupHost: Send + Sync {
    /// Make one. Once `stop` is set (the run was cancelled), give up as soon
    /// as it can, leave no partial file and remove no older backup.
    fn back_up(&self, request: &BackupRequest, stop: Arc<AtomicBool>)
        -> Result<BackupDone, String>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{InstanceDb, JobInput};
    use crate::secrets::{MemorySecretStore, SecretStore};

    fn job(job_type: &str, type_config: Option<&str>) -> JobInput {
        JobInput {
            name: "j".into(),
            description: None,
            working_dir: "/tmp".into(),
            auto_approve_tools: false,
            job_type: job_type.into(),
            schedule_kind: "manual".into(),
            schedule_config: None,
            next_due_at: None,
            type_config: type_config.map(String::from),
            model_remote_base_url: None,
            model_remote_api_key: None,
            model_remote_api_key_id: None,
            model_remote_model_id: None,
            model_remote_context_size: None,
            model_remote_vision_supported: None,
            model_advanced: None,
            parent_job_id: None,
            parent_run_id: None,
        }
    }

    #[test]
    fn only_a_back_up_job_with_a_good_reference_keeps_a_secret() {
        let none: Vec<String> = Vec::new();
        let cfg = Some(r#"{"keep":7,"passphraseRef":"ab12-cd"}"#);
        assert_eq!(job_secrets("backup", cfg), ["backup:ab12-cd"]);
        assert_eq!(job_secrets("research", cfg), none);
        assert_eq!(job_secrets("backup", Some(r#"{"keep":7}"#)), none);
        assert_eq!(
            job_secrets("backup", Some(r#"{"passphraseRef":"../x"}"#)),
            none
        );
        assert_eq!(job_secrets("backup", Some("not json")), none);
        assert_eq!(job_secrets("backup", None), none);
        let both = Some(r#"{"passphraseRef":"aa","sftp":{"keyPassphraseRef":"bb"}}"#);
        assert_eq!(job_secrets("backup", both), ["backup:aa", "backup:bb"]);
        let all = Some(
            r#"{"passphraseRef":"aa","sftp":{"keyPassphraseRef":"bb"},"s3":{"secretKeyRef":"cc"},"drive":{"tokenRef":"dd"}}"#,
        );
        assert_eq!(
            job_secrets("backup", all),
            ["backup:aa", "backup:bb", "backup:cc", "backup:dd"]
        );
    }

    #[test]
    fn a_drive_place_names_the_folder_and_account() {
        let t = DriveTarget {
            folder: "Haruspex backups".into(),
            account: "me@example.com".into(),
            client_id: "id".into(),
            client_secret: "s3cr3t-value".into(),
            refresh_token: "r3fr3sh-value".into(),
        };
        assert_eq!(
            t.place(),
            "Haruspex backups in me@example.com's Google Drive"
        );
        let debug = format!("{t:?}");
        assert!(
            !debug.contains("s3cr3t") && !debug.contains("r3fr3sh"),
            "{debug}"
        );
        let anon = DriveTarget {
            account: String::new(),
            ..t
        };
        assert_eq!(anon.place(), "Haruspex backups in Google Drive");
    }

    #[test]
    fn an_s3_place_names_the_bucket_folder_and_host() {
        let t = S3Target {
            endpoint: "https://s3.eu-west-1.amazonaws.com/".into(),
            region: "eu-west-1".into(),
            bucket: "b".into(),
            prefix: "haruspex/".into(),
            access_key: "AK".into(),
            secret_key: "shh".into(),
        };
        assert_eq!(t.place(), "b/haruspex on s3.eu-west-1.amazonaws.com");
        let bare = S3Target {
            prefix: String::new(),
            ..t.clone()
        };
        assert_eq!(bare.place(), "b on s3.eu-west-1.amazonaws.com");
        assert!(!format!("{t:?}").contains("shh"));
    }

    #[test]
    fn deleting_a_back_up_job_deletes_its_passphrase_and_nothing_else() {
        const ANN: &str = "0b5e7a3c-1d2f-4e6a-8b9c-0d1e2f3a4b5c";
        let tmp = tempfile::tempdir().unwrap();
        let db = InstanceDb::open(&tmp.path().join("i.db")).unwrap().user();
        let secrets = MemorySecretStore::new()
            .with_secret("backup:aa", "horse")
            .with_secret(format!("u:{ANN}:backup:aa"), "battery")
            .with_secret("backup:bb", "staple")
            .with_secret("backup:cc", "key");
        let backup = db
            .create_job(&job(
                "backup",
                Some(r#"{"passphraseRef":"aa","sftp":{"keyPassphraseRef":"cc"}}"#),
            ))
            .unwrap();
        let other = db.create_job(&job("research", None)).unwrap();

        delete_job(&db, &secrets, None, backup).unwrap();
        assert!(db.get_job(backup).is_err());
        assert_eq!(secrets.get_secret("backup:aa").unwrap(), None);
        assert_eq!(secrets.get_secret("backup:cc").unwrap(), None);
        // Another user's secret of the same name, and another job's, stay.
        assert!(secrets
            .get_secret(&format!("u:{ANN}:backup:aa"))
            .unwrap()
            .is_some());
        assert!(secrets.get_secret("backup:bb").unwrap().is_some());

        delete_job(&db, &secrets, None, other).unwrap();
        assert!(db.get_job(other).is_err());
    }
}
