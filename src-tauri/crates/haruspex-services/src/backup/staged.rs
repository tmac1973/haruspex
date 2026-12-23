//! Restoring a whole-instance backup from the desktop window. The app can't
//! replace its data folder while it runs on it, so the window checks the
//! file ([`inspect`]) and stages it ([`stage`], which writes [`PENDING`]),
//! then the app restarts. At the next start, before the database opens, the
//! app runs it ([`run_staged`]) and leaves how it went in [`OUTCOME`] for
//! the window to show once ([`take_outcome`]).
//!
//! The restore is [`super::restore`]: what it replaces goes to
//! `restore-previous-<time>/`. Given the passphrase, the backup's saved
//! secrets go into this machine's store too (others here stay); the
//! passphrase waits for the restart in the secret store ([`PASSPHRASE`]),
//! never in a file. Without it, saved secrets stay as they are.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The restore the next start runs, in the data folder.
pub const PENDING: &str = "restore-pending.json";
/// How the last staged restore went, until the window has shown it.
pub const OUTCOME: &str = "restore-outcome.json";
/// Where a backup fetched from another machine waits for its restore (a
/// folder a backup leaves out, so the restore doesn't move it aside). It is
/// emptied once the restore has run.
pub const DOWNLOADS: &str = "restore-download";
/// The secret the staged restore's passphrase waits in until the restart.
pub const PASSPHRASE: &str = "backup:restore-pending";

/// What a backup file holds, for the window to show before it restores.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export, rename = "BackupSummary")]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// The file, as a full path.
    pub file: String,
    /// When it was made (RFC 3339, the computer's time zone then).
    pub created_at: String,
    /// The Haruspex that made it.
    pub app_version: String,
    pub with_models: bool,
    /// How many saved secrets it holds sealed; none when it holds none.
    pub secrets: Option<u32>,
    #[ts(type = "number")]
    pub bytes: u64,
    /// The whole backup is encrypted. Read without its passphrase, only
    /// `file`, `bytes` and `createdAt` (from its name) are known: the app
    /// version is empty, and it needs the passphrase to restore.
    pub encrypted: bool,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    file: PathBuf,
}

/// How a staged restore went.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export, rename = "BackupRestoreOutcome")]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub file: String,
    /// Why it failed; `None` when it worked. A failed restore changes nothing.
    pub error: Option<String>,
    /// When the backup was made, when it worked.
    pub created_at: Option<String>,
    /// Where what it replaced went, when it replaced anything.
    pub previous: Option<String>,
    /// How many saved secrets it put back; `None` when it put back none.
    #[serde(default)]
    pub secrets: Option<u32>,
}

impl Outcome {
    fn failed(file: String, error: String) -> Self {
        Self {
            file,
            error: Some(error),
            created_at: None,
            previous: None,
            secrets: None,
        }
    }
}

/// Check `file` as a restore would, and say what it holds. An encrypted
/// one says only that it is.
pub fn inspect(file: &Path) -> Result<Summary, String> {
    inspect_with(file, None)
}

/// [`inspect`], reading inside an encrypted backup with `passphrase`, which
/// checks it.
fn inspect_with(file: &Path, passphrase: Option<&str>) -> Result<Summary, String> {
    let bytes = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
    let name = file.display().to_string();
    let encrypted = super::crypt::is_encrypted(file)?;
    if encrypted && passphrase.is_none() {
        return Ok(sealed(name, bytes));
    }
    let manifest = super::read_manifest(file, passphrase)?;
    Ok(Summary {
        encrypted,
        ..summary(name, manifest, bytes)
    })
}

/// What a backup named `file`, of `bytes`, with `manifest`, holds.
pub fn summary(file: String, manifest: super::Manifest, bytes: u64) -> Summary {
    Summary {
        file,
        created_at: manifest.created_at,
        app_version: manifest.app_version,
        with_models: manifest.with_models,
        secrets: manifest.secrets.map(|n| n as u32),
        bytes,
        encrypted: false,
    }
}

/// What an encrypted backup named `file`, of `bytes`, shows without its
/// passphrase: when it was made, from its name.
fn sealed(file: String, bytes: u64) -> Summary {
    let base = file.rsplit(['/', '\\']).next().unwrap_or(&file);
    Summary {
        created_at: super::job::made_at(base).unwrap_or_default(),
        file,
        app_version: String::new(),
        with_models: false,
        secrets: None,
        bytes,
        encrypted: true,
    }
}

/// What the backup named `file`, of `bytes`, holds, from `start`, its
/// first bytes (as a remote target reads them): checked as a restore would,
/// or only that it is encrypted.
pub fn summary_of_start(file: String, start: Vec<u8>, bytes: u64) -> Result<Summary, String> {
    if super::crypt::starts_encrypted(&start) {
        return Ok(sealed(file, bytes));
    }
    let manifest = super::read_manifest_from(std::io::Cursor::new(start), Path::new(&file), None)?;
    Ok(summary(file, manifest, bytes))
}

/// The folder in `data` a backup fetched for a restore goes in.
pub fn downloads(data: &Path) -> PathBuf {
    data.join(DOWNLOADS)
}

/// Check `file` and have the next start of the app in `data` restore it,
/// with its saved secrets when `passphrase` opens them. The file has to be
/// outside `data`, since the restore moves parts of it aside, or in its
/// [`DOWNLOADS`] folder, which it doesn't.
pub fn stage(data: &Path, file: &Path, passphrase: Option<&str>) -> Result<Summary, String> {
    let file =
        std::fs::canonicalize(file).map_err(|e| format!("Can't open {}: {e}", file.display()))?;
    let canon_data = std::fs::canonicalize(data).unwrap_or_else(|_| data.to_path_buf());
    let fetched =
        std::fs::canonicalize(downloads(data)).is_ok_and(|d| file.parent() == Some(d.as_path()));
    if file.starts_with(&canon_data) && !fetched {
        return Err(
            "The backup is inside Haruspex's own data folder. Copy it somewhere else first.".into(),
        );
    }
    let passphrase = passphrase.filter(|p| !p.is_empty());
    if super::crypt::is_encrypted(&file)? && passphrase.is_none() {
        return Err("This backup is encrypted: give its passphrase to restore it.".into());
    }
    let summary = inspect_with(&file, passphrase)?;
    if let Some(p) = passphrase {
        if summary.secrets.is_none() && !summary.encrypted {
            return Err("This backup holds no saved secrets: leave the passphrase empty.".into());
        }
        super::read_secrets(&file, p)?;
    }
    // A passphrase left by an earlier staging that never ran goes first.
    forget_passphrase();
    if let Some(p) = passphrase {
        crate::secrets::import_all(&BTreeMap::from([(PASSPHRASE.to_string(), p.to_string())]))?;
    }
    let json = serde_json::to_vec_pretty(&Pending { file }).map_err(|e| e.to_string())?;
    let partial = data.join(format!("{PENDING}.partial"));
    std::fs::write(&partial, json)
        .and_then(|()| std::fs::rename(&partial, data.join(PENDING)))
        .map_err(|e| format!("Can't stage the restore: {e}"))?;
    Ok(summary)
}

fn forget_passphrase() {
    if let Err(e) = crate::secrets::delete_prefixed(PASSPHRASE) {
        log::warn!("[restore] can't forget the passphrase: {e}");
    }
}

/// The backup the next start restores, if one is staged.
pub fn staged(data: &Path) -> Option<PathBuf> {
    let bytes = std::fs::read(data.join(PENDING)).ok()?;
    serde_json::from_slice::<Pending>(&bytes)
        .ok()
        .map(|p| p.file)
}

/// Run the restore staged in `data`, if there is one, and keep how it went.
/// Call it before anything opens the data folder, once `secrets::init` has
/// run. The marker and the passphrase go first, so a restore that crashes
/// the app isn't tried again at every start: the next one undoes it, and
/// says so.
pub fn run_staged(data: &Path) -> Option<Outcome> {
    let interrupted = undo_interrupted(data);
    let marker = data.join(PENDING);
    if std::fs::symlink_metadata(&marker).is_err() {
        return interrupted.map(|outcome| keep(data, outcome));
    }
    let file = staged(data);
    if let Err(e) = std::fs::remove_file(&marker) {
        log::error!(
            "[restore] can't remove {}: {e}; not restoring",
            marker.display()
        );
        return None;
    }
    let passphrase = crate::secrets::get_blocking(PASSPHRASE).ok().flatten();
    if passphrase.is_some() {
        forget_passphrase();
    }
    let outcome = match file {
        None => Outcome::failed(
            String::new(),
            "The staged restore was damaged, so nothing was restored.".into(),
        ),
        Some(file) => match super::restore(data, &file, passphrase.as_deref()) {
            Ok(report) => Outcome {
                file: file.display().to_string(),
                error: None,
                created_at: Some(report.manifest.created_at),
                previous: report.previous.map(|p| p.display().to_string()),
                secrets: report.secrets.map(|n| n as u32),
            },
            Err(e) => Outcome::failed(file.display().to_string(), e),
        },
    };
    Some(keep(data, outcome))
}

/// Put back what a restore was changing when the computer stopped, unless
/// another process is at that restore now.
fn undo_interrupted(data: &Path) -> Option<Outcome> {
    if !super::interrupted::is_noted(data) {
        return None;
    }
    let _held = super::try_lock(data)
        .map_err(|e| log::warn!("[restore] {e}"))
        .ok()?;
    let was = super::interrupted::undo(data)?;
    Some(Outcome::failed(was.file.display().to_string(), was.message))
}

/// Leave `outcome` for the window to show, and tidy up after the restore.
fn keep(data: &Path, outcome: Outcome) -> Outcome {
    // A backup fetched for this restore has done its job.
    let fetched = downloads(data);
    if fetched.exists() {
        if let Err(e) = std::fs::remove_dir_all(&fetched) {
            log::warn!("[restore] can't remove {}: {e}", fetched.display());
        }
    }
    match &outcome.error {
        None => log::info!("[restore] restored {}", outcome.file),
        Some(e) => log::error!("[restore] {} not restored: {e}", outcome.file),
    }
    if let Ok(json) = serde_json::to_vec_pretty(&outcome) {
        if let Err(e) = std::fs::write(data.join(OUTCOME), json) {
            log::warn!("[restore] can't keep the outcome: {e}");
        }
    }
    outcome
}

/// How the last staged restore went, once: the file goes when it is read.
pub fn take_outcome(data: &Path) -> Option<Outcome> {
    let path = data.join(OUTCOME);
    let bytes = std::fs::read(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::InstanceDb;

    fn instance(dir: &Path, title: &str) {
        let db = InstanceDb::open(&dir.join(super::super::DATABASE)).unwrap();
        db.user().create_conversation("c1", title).unwrap();
        std::fs::create_dir_all(dir.join("notebook_files")).unwrap();
        std::fs::write(dir.join("notebook_files/a.txt"), title).unwrap();
    }

    fn title(dir: &Path) -> String {
        let db = InstanceDb::open(&dir.join(super::super::DATABASE)).unwrap();
        db.user().list_conversations().unwrap()[0].title.clone()
    }

    #[test]
    fn a_staged_backup_is_restored_at_the_next_start_and_said_once() {
        let made = tempfile::tempdir().unwrap();
        instance(made.path(), "From the backup");
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("b.tar.gz");
        super::super::backup(made.path(), &file, false, None).unwrap();

        let here = tempfile::tempdir().unwrap();
        instance(here.path(), "Here now");
        let summary = stage(here.path(), &file, None).unwrap();
        assert!(!summary.with_models);
        assert!(summary.bytes > 0);
        assert_eq!(
            staged(here.path()),
            Some(std::fs::canonicalize(&file).unwrap())
        );
        // Nothing changes until the next start.
        assert_eq!(title(here.path()), "Here now");

        let outcome = run_staged(here.path()).unwrap();
        assert_eq!(outcome.error, None);
        assert!(outcome.previous.is_some());
        assert_eq!(title(here.path()), "From the backup");
        assert_eq!(
            std::fs::read_to_string(here.path().join("notebook_files/a.txt")).unwrap(),
            "From the backup"
        );
        assert!(run_staged(here.path()).is_none());
        assert_eq!(take_outcome(here.path()), Some(outcome));
        assert_eq!(take_outcome(here.path()), None);
    }

    /// A backup with one secret sealed with `pass`, and no data: enough to
    /// inspect and to check a passphrase against.
    fn sealed_backup(file: &Path, pass: &str) {
        use super::super::{append_bytes, seal, MANIFEST, SECRETS};
        let f = std::fs::File::create(file).unwrap();
        let gz = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        let manifest = serde_json::json!({
            "format": 1, "app_version": "0.3.3", "schema_version": 1,
            "created_at": "2026-12-20T03:00:00+00:00", "with_models": false,
            "secrets": 1, "items": ["haruspex.db"], "left_out": []
        });
        let secrets = BTreeMap::from([("apikey:a".to_string(), "k".to_string())]);
        append_bytes(&mut tar, MANIFEST, manifest.to_string().as_bytes()).unwrap();
        append_bytes(&mut tar, SECRETS, &seal(&secrets, pass).unwrap()).unwrap();
        tar.into_inner().unwrap().finish().unwrap();
    }

    #[test]
    fn the_secrets_open_only_with_their_passphrase() {
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("b.tar.gz");
        sealed_backup(&file, "horse");
        assert_eq!(inspect(&file).unwrap().secrets, Some(1));
        assert_eq!(super::super::read_secrets(&file, "horse").unwrap().len(), 1);
        let wrong = super::super::read_secrets(&file, "battery").unwrap_err();
        assert!(wrong.contains("Wrong passphrase"), "{wrong}");
        // Checked before anything is staged.
        let here = tempfile::tempdir().unwrap();
        assert!(stage(here.path(), &file, Some("battery")).is_err());
        assert_eq!(staged(here.path()), None);
    }

    #[test]
    fn a_passphrase_for_a_backup_with_no_secrets_is_refused() {
        let made = tempfile::tempdir().unwrap();
        instance(made.path(), "From the backup");
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("b.tar.gz");
        super::super::backup(made.path(), &file, false, None).unwrap();
        let here = tempfile::tempdir().unwrap();
        let err = stage(here.path(), &file, Some("horse")).unwrap_err();
        assert!(err.contains("holds no saved secrets"), "{err}");
    }

    #[test]
    fn a_file_that_isnt_a_backup_is_refused_before_anything_is_staged() {
        let here = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("notes.tar.gz");
        std::fs::write(&file, b"not a tarball").unwrap();
        assert!(stage(here.path(), &file, None).is_err());
        assert_eq!(staged(here.path()), None);
        assert!(run_staged(here.path()).is_none());
    }

    #[test]
    fn a_backup_inside_the_data_folder_is_refused() {
        let here = tempfile::tempdir().unwrap();
        instance(here.path(), "Here now");
        let file = here.path().join("b.tar.gz");
        let other = tempfile::tempdir().unwrap();
        super::super::backup(here.path(), &other.path().join("b.tar.gz"), false, None).unwrap();
        std::fs::copy(other.path().join("b.tar.gz"), &file).unwrap();
        let err = stage(here.path(), &file, None).unwrap_err();
        assert!(err.contains("inside Haruspex's own data folder"), "{err}");
    }

    #[test]
    fn a_fetched_backup_restores_from_its_folder_which_then_goes() {
        let made = tempfile::tempdir().unwrap();
        instance(made.path(), "From the backup");
        let here = tempfile::tempdir().unwrap();
        instance(here.path(), "Here now");
        let folder = downloads(here.path());
        std::fs::create_dir_all(folder.join("deeper")).unwrap();
        let file = folder.join("b.tar.gz");
        super::super::backup(made.path(), &file, false, None).unwrap();
        // Only the folder itself, not one inside it.
        std::fs::copy(&file, folder.join("deeper/b.tar.gz")).unwrap();
        assert!(stage(here.path(), &folder.join("deeper/b.tar.gz"), None).is_err());

        stage(here.path(), &file, None).unwrap();
        let outcome = run_staged(here.path()).unwrap();
        assert_eq!(outcome.error, None);
        assert_eq!(title(here.path()), "From the backup");
        assert!(!folder.exists());
        // A backup leaves the folder out.
        assert!(super::super::left_out(DOWNLOADS, false));
    }

    #[test]
    fn a_failed_restore_changes_nothing_and_says_why() {
        let here = tempfile::tempdir().unwrap();
        instance(here.path(), "Here now");
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("b.tar.gz");
        super::super::backup(here.path(), &file, false, None).unwrap();
        stage(here.path(), &file, None).unwrap();
        std::fs::write(&file, b"damaged since").unwrap();

        let outcome = run_staged(here.path()).unwrap();
        assert!(outcome.error.is_some());
        assert_eq!(title(here.path()), "Here now");
    }

    #[test]
    fn one_users_export_is_not_a_whole_backup() {
        let data = tempfile::tempdir().unwrap();
        let db = InstanceDb::open(&data.path().join(super::super::DATABASE)).unwrap();
        let users = crate::owner::users::Users::new(db);
        let bob = users.add("bob", "correct horse battery", false).unwrap();
        let dir = haruspex_core::user_files::user_dir(data.path(), &bob.id).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        InstanceDb::open(&dir.join(haruspex_core::user_files::USER_DB)).unwrap();
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("bob.tar.gz");
        super::super::user::export(data.path(), "bob", &file, None).unwrap();
        let err = inspect(&file).unwrap_err();
        assert!(err.contains("import-user"), "{err}");
    }
}
