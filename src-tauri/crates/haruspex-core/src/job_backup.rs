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
