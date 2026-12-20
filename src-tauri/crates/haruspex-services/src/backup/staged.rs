//! Restoring a whole-instance backup from the desktop window. The app can't
//! replace its data folder while it runs on it, so the window checks the
//! file ([`inspect`]) and stages it ([`stage`], which writes [`PENDING`]),
//! then the app restarts. At the next start, before the database opens, the
//! app runs it ([`run_staged`]) and leaves how it went in [`OUTCOME`] for
//! the window to show once ([`take_outcome`]).
//!
//! The restore is [`super::restore`] with no passphrase: what it replaces
//! goes to `restore-previous-<time>/`, and saved secrets stay as they are.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The restore the next start runs, in the data folder.
pub const PENDING: &str = "restore-pending.json";
/// How the last staged restore went, until the window has shown it.
pub const OUTCOME: &str = "restore-outcome.json";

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
}

/// Check `file` as a restore would, and say what it holds.
pub fn inspect(file: &Path) -> Result<Summary, String> {
    let manifest = super::read_manifest(file)?;
    let bytes = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
    Ok(Summary {
        file: file.display().to_string(),
        created_at: manifest.created_at,
        app_version: manifest.app_version,
        with_models: manifest.with_models,
        secrets: manifest.secrets.map(|n| n as u32),
        bytes,
    })
}

/// Check `file` and have the next start of the app in `data` restore it.
/// The file has to be outside `data`: the restore moves parts of it aside.
pub fn stage(data: &Path, file: &Path) -> Result<Summary, String> {
    let file =
        std::fs::canonicalize(file).map_err(|e| format!("Can't open {}: {e}", file.display()))?;
    let canon_data = std::fs::canonicalize(data).unwrap_or_else(|_| data.to_path_buf());
    if file.starts_with(&canon_data) {
        return Err(
            "The backup is inside Haruspex's own data folder. Copy it somewhere else first.".into(),
        );
    }
    let summary = inspect(&file)?;
    let json = serde_json::to_vec_pretty(&Pending { file }).map_err(|e| e.to_string())?;
    let partial = data.join(format!("{PENDING}.partial"));
    std::fs::write(&partial, json)
        .and_then(|()| std::fs::rename(&partial, data.join(PENDING)))
        .map_err(|e| format!("Can't stage the restore: {e}"))?;
    Ok(summary)
}

/// The backup the next start restores, if one is staged.
pub fn staged(data: &Path) -> Option<PathBuf> {
    let bytes = std::fs::read(data.join(PENDING)).ok()?;
    serde_json::from_slice::<Pending>(&bytes)
        .ok()
        .map(|p| p.file)
}

/// Run the restore staged in `data`, if there is one, and keep how it went.
/// Call it before anything opens the data folder. The marker goes first, so
/// a restore that crashes the app isn't tried again at every start.
pub fn run_staged(data: &Path) -> Option<Outcome> {
    let marker = data.join(PENDING);
    if std::fs::symlink_metadata(&marker).is_err() {
        return None;
    }
    let file = staged(data);
    if let Err(e) = std::fs::remove_file(&marker) {
        log::error!(
            "[restore] can't remove {}: {e}; not restoring",
            marker.display()
        );
        return None;
    }
    let outcome = match file {
        None => Outcome {
            file: String::new(),
            error: Some("The staged restore was damaged, so nothing was restored.".into()),
            created_at: None,
            previous: None,
        },
        Some(file) => match super::restore(data, &file, None) {
            Ok(report) => Outcome {
                file: file.display().to_string(),
                error: None,
                created_at: Some(report.manifest.created_at),
                previous: report.previous.map(|p| p.display().to_string()),
            },
            Err(e) => Outcome {
                file: file.display().to_string(),
                error: Some(e),
                created_at: None,
                previous: None,
            },
        },
    };
    match &outcome.error {
        None => log::info!("[restore] restored {}", outcome.file),
        Some(e) => log::error!("[restore] {} not restored: {e}", outcome.file),
    }
    if let Ok(json) = serde_json::to_vec_pretty(&outcome) {
        if let Err(e) = std::fs::write(data.join(OUTCOME), json) {
            log::warn!("[restore] can't keep the outcome: {e}");
        }
    }
    Some(outcome)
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
        let summary = stage(here.path(), &file).unwrap();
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

    #[test]
    fn a_file_that_isnt_a_backup_is_refused_before_anything_is_staged() {
        let here = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("notes.tar.gz");
        std::fs::write(&file, b"not a tarball").unwrap();
        assert!(stage(here.path(), &file).is_err());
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
        let err = stage(here.path(), &file).unwrap_err();
        assert!(err.contains("inside Haruspex's own data folder"), "{err}");
    }

    #[test]
    fn a_failed_restore_changes_nothing_and_says_why() {
        let here = tempfile::tempdir().unwrap();
        instance(here.path(), "Here now");
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("b.tar.gz");
        super::super::backup(here.path(), &file, false, None).unwrap();
        stage(here.path(), &file).unwrap();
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
