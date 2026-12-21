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
    /// The folder the archive goes in, canonical and checked.
    pub folder: PathBuf,
    /// Whose data: a server user's id, or `None` for the whole instance.
    pub user_id: Option<String>,
    /// How many backups to keep in `folder`, the new one included. Older
    /// ones the job named are removed; nothing else in the folder is.
    pub keep: u32,
    /// Put the downloaded models in too (whole-instance backups only).
    pub with_models: bool,
    /// Seal the saved secrets in with this; `None` leaves them out.
    pub passphrase: Option<String>,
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

/// The secret a job keeps, before `secrets::owned_key` puts it under its
/// server user: a Back up job's passphrase. `None` for any other job.
pub fn job_secret(job_type: &str, type_config: Option<&str>) -> Option<String> {
    if job_type != "backup" {
        return None;
    }
    let cfg: serde_json::Value = serde_json::from_str(type_config?).ok()?;
    passphrase_key(cfg.get("passphraseRef")?.as_str()?)
}

/// Delete job `id` from `db`, then the secret it keeps ([`job_secret`]) for
/// server user `user`. The job goes even when the secret can't; that is
/// logged.
pub fn delete_job(
    db: &crate::db::UserDb,
    secrets: &dyn crate::secrets::SecretStore,
    user: Option<&str>,
    id: i64,
) -> Result<(), String> {
    let secret = db
        .get_job(id)
        .ok()
        .and_then(|job| job_secret(&job.job_type, job.type_config.as_deref()));
    db.delete_job(id)?;
    if let Some(key) = secret {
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
    pub file: PathBuf,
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
        let cfg = Some(r#"{"keep":7,"passphraseRef":"ab12-cd"}"#);
        assert_eq!(job_secret("backup", cfg), Some("backup:ab12-cd".into()));
        assert_eq!(job_secret("research", cfg), None);
        assert_eq!(job_secret("backup", Some(r#"{"keep":7}"#)), None);
        assert_eq!(
            job_secret("backup", Some(r#"{"passphraseRef":"../x"}"#)),
            None
        );
        assert_eq!(job_secret("backup", Some("not json")), None);
        assert_eq!(job_secret("backup", None), None);
    }

    #[test]
    fn deleting_a_back_up_job_deletes_its_passphrase_and_nothing_else() {
        const ANN: &str = "0b5e7a3c-1d2f-4e6a-8b9c-0d1e2f3a4b5c";
        let tmp = tempfile::tempdir().unwrap();
        let db = InstanceDb::open(&tmp.path().join("i.db")).unwrap().user();
        let secrets = MemorySecretStore::new()
            .with_secret("backup:aa", "horse")
            .with_secret(format!("u:{ANN}:backup:aa"), "battery")
            .with_secret("backup:bb", "staple");
        let backup = db
            .create_job(&job("backup", Some(r#"{"passphraseRef":"aa"}"#)))
            .unwrap();
        let other = db.create_job(&job("research", None)).unwrap();

        delete_job(&db, &secrets, None, backup).unwrap();
        assert!(db.get_job(backup).is_err());
        assert_eq!(secrets.get_secret("backup:aa").unwrap(), None);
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
