//! The backup job's host: an archive of the instance ([`super::backup`]) or
//! of one server user ([`super::user::export_user`]) written into a folder
//! as `haruspex-backup-<time>.tar.gz`, then the oldest of those beyond the
//! job's `keep` removed. Nothing else in the folder is touched.
//!
//! Saved secrets go in sealed with the job's passphrase, when it has one
//! (`secrets.enc`, as `haruspex-server backup --passphrase-file` writes);
//! without one they are left out.

use haruspex_core::job_backup::{BackupDone, BackupRequest, JobBackupHost};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::db::InstanceDb;

/// What every backup the job writes is called, before its time.
const PREFIX: &str = "haruspex-backup-";
const SUFFIX: &str = ".tar.gz";

/// Backups for the job, of the instance in `data`.
pub struct OsBackupHost {
    data: PathBuf,
    db: InstanceDb,
}

impl OsBackupHost {
    pub fn new(data: impl Into<PathBuf>, db: InstanceDb) -> Self {
        Self {
            data: data.into(),
            db,
        }
    }
}

impl JobBackupHost for OsBackupHost {
    fn back_up(
        &self,
        request: &BackupRequest,
        stop: Arc<AtomicBool>,
    ) -> Result<BackupDone, String> {
        let stop = super::Stop::on(stop);
        let file = free_name(&request.folder, chrono::Local::now());
        let pass = request.passphrase.as_deref();
        let (bytes, secrets) = match &request.user_id {
            None => {
                let report =
                    super::backup_until(&self.data, &file, request.with_models, pass, &stop)?;
                (report.bytes, report.manifest.secrets)
            }
            Some(id) => {
                let user = self.db.get_user(id)?.ok_or("This user was removed.")?;
                let theirs = match pass {
                    Some(_) => Some(crate::secrets::export_prefixed(&format!("u:{id}:"))?),
                    None => None,
                };
                let report = super::user::export_user_until(
                    &self.data,
                    &user,
                    &file,
                    theirs.as_ref().zip(pass),
                    &stop,
                )?;
                (report.bytes, report.manifest.secrets)
            }
        };
        // A stop that came after the archive was finished still leaves the
        // older backups alone.
        if stop.stopped() {
            let _ = std::fs::remove_file(&file);
            return Err(super::STOPPED.into());
        }
        let removed = prune(&request.folder, request.keep)?;
        Ok(BackupDone {
            file,
            bytes,
            secrets,
            removed,
        })
    }
}

/// `haruspex-backup-<time>.tar.gz` in `folder`, with `-2`, `-3`… after the
/// time when one by that name is there already.
fn free_name(folder: &Path, now: chrono::DateTime<chrono::Local>) -> PathBuf {
    let stamp = now.format("%Y%m%d-%H%M%S").to_string();
    let mut n = 1;
    loop {
        let name = match n {
            1 => format!("{PREFIX}{stamp}{SUFFIX}"),
            _ => format!("{PREFIX}{stamp}-{n}{SUFFIX}"),
        };
        let path = folder.join(name);
        if std::fs::symlink_metadata(&path).is_err() {
            return path;
        }
        n += 1;
    }
}

/// Whether `name` is one the job wrote: the prefix, a time, the suffix.
fn is_ours(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .and_then(|rest| rest.strip_suffix(SUFFIX))
        .is_some_and(|stamp| {
            let mut parts = stamp.splitn(3, '-');
            let date = parts.next().unwrap_or_default();
            let time = parts.next().unwrap_or_default();
            let digits = |s: &str, len| s.len() == len && s.bytes().all(|b| b.is_ascii_digit());
            digits(date, 8)
                && digits(time, 6)
                && parts.next().is_none_or(|n| n.parse::<u32>().is_ok())
        })
}

/// Remove the job's backups in `folder` beyond the newest `keep`, oldest
/// first, and name them. Names sort by time, so the newest sort last.
fn prune(folder: &Path, keep: u32) -> Result<Vec<String>, String> {
    let ours = oldest_first(folder)?;
    let extra = ours.len().saturating_sub(keep.max(1) as usize);
    let mut removed = Vec::new();
    for name in ours.into_iter().take(extra) {
        match std::fs::remove_file(folder.join(&name)) {
            Ok(()) => removed.push(name),
            Err(e) => log::warn!("[backup] couldn't remove the old backup {name}: {e}"),
        }
    }
    Ok(removed)
}

/// The job's backups in `folder`, newest first, each checked as a restore
/// would check it. One that can't be read (a whole backup it isn't, or a
/// damaged one) is left out and logged; nothing else in the folder is read.
pub fn list(folder: &Path) -> Result<Vec<super::staged::Summary>, String> {
    Ok(oldest_first(folder)?
        .into_iter()
        .rev()
        .filter_map(|name| {
            super::staged::inspect(&folder.join(&name))
                .map_err(|e| log::warn!("[backup] {name} isn't listed: {e}"))
                .ok()
        })
        .collect())
}

/// The names of the job's backups in `folder`, oldest first. Names sort by
/// time, then by `-n`.
fn oldest_first(folder: &Path) -> Result<Vec<String>, String> {
    let mut ours: Vec<(String, (String, u32))> = std::fs::read_dir(folder)
        .map_err(|e| format!("Can't read {}: {e}", folder.display()))?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| is_ours(name))
        .map(|name| {
            let key = sort_key(&name);
            (name, key)
        })
        .collect();
    ours.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(ours.into_iter().map(|(name, _)| name).collect())
}

/// A backup's time, then its `-n`, for sorting oldest first.
fn sort_key(name: &str) -> (String, u32) {
    let stamp = &name[PREFIX.len()..name.len() - SUFFIX.len()];
    match stamp.get(15..) {
        Some(rest) if rest.starts_with('-') => {
            (stamp[..15].to_string(), rest[1..].parse().unwrap_or(1))
        }
        _ => (stamp.to_string(), 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn touch(dir: &Path, name: &str) {
        std::fs::write(dir.join(name), b"x").unwrap();
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        out.sort();
        out
    }

    #[test]
    fn lists_its_own_readable_backups_newest_first() {
        let made = tempfile::tempdir().unwrap();
        crate::db::InstanceDb::open(&made.path().join(super::super::DATABASE)).unwrap();
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "haruspex-backup-20261219-030000.tar.gz",
            "haruspex-backup-20261220-030000.tar.gz",
            "haruspex-backup-20261220-030000-2.tar.gz",
            "other.tar.gz",
        ] {
            super::super::backup(made.path(), &dir.path().join(name), false, None).unwrap();
        }
        // Named like one, but not a backup.
        touch(dir.path(), "haruspex-backup-20261221-030000.tar.gz");

        let listed: Vec<String> = list(dir.path())
            .unwrap()
            .into_iter()
            .map(|s| {
                Path::new(&s.file)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(
            listed,
            [
                "haruspex-backup-20261220-030000-2.tar.gz",
                "haruspex-backup-20261220-030000.tar.gz",
                "haruspex-backup-20261219-030000.tar.gz",
            ]
        );
        assert!(list(&dir.path().join("gone")).is_err());
    }

    #[test]
    fn knows_its_own_backups_by_name() {
        assert!(is_ours("haruspex-backup-20261220-030000.tar.gz"));
        assert!(is_ours("haruspex-backup-20261220-030000-2.tar.gz"));
        assert!(!is_ours("haruspex-backup-20261220-030000.tar.gz.partial"));
        assert!(!is_ours("haruspex-backup-latest.tar.gz"));
        assert!(!is_ours("haruspex-backup-2026122-030000.tar.gz"));
        assert!(!is_ours("haruspex-backup-20261220-030000-x.tar.gz"));
        assert!(!is_ours("photos.tar.gz"));
    }

    #[test]
    fn keeps_the_newest_and_leaves_everything_else() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "haruspex-backup-20261218-030000.tar.gz",
            "haruspex-backup-20261219-030000.tar.gz",
            "haruspex-backup-20261219-030000-2.tar.gz",
            "haruspex-backup-20261220-030000.tar.gz",
            "haruspex-backup-20261220-030000.tar.gz.partial",
            "notes.txt",
        ] {
            touch(dir.path(), name);
        }
        let removed = prune(dir.path(), 2).unwrap();
        assert_eq!(
            removed,
            [
                "haruspex-backup-20261218-030000.tar.gz",
                "haruspex-backup-20261219-030000.tar.gz"
            ]
        );
        assert_eq!(
            names(dir.path()),
            [
                "haruspex-backup-20261219-030000-2.tar.gz",
                "haruspex-backup-20261220-030000.tar.gz",
                "haruspex-backup-20261220-030000.tar.gz.partial",
                "notes.txt"
            ]
        );
        assert!(prune(dir.path(), 5).unwrap().is_empty());
    }

    #[test]
    fn a_second_backup_in_the_same_second_gets_its_own_name() {
        let dir = tempfile::tempdir().unwrap();
        let now = chrono::Local
            .with_ymd_and_hms(2026, 12, 20, 3, 0, 0)
            .unwrap();
        let first = free_name(dir.path(), now);
        assert_eq!(
            first.file_name().unwrap(),
            "haruspex-backup-20261220-030000.tar.gz"
        );
        touch(dir.path(), "haruspex-backup-20261220-030000.tar.gz");
        assert_eq!(
            free_name(dir.path(), now).file_name().unwrap(),
            "haruspex-backup-20261220-030000-2.tar.gz"
        );
    }

    #[test]
    fn backs_up_the_instance_into_the_folder() {
        let data = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let db = InstanceDb::open(&data.path().join(super::super::DATABASE)).unwrap();
        db.user().create_conversation("c1", "Kept").unwrap();
        touch(out.path(), "haruspex-backup-20200101-000000.tar.gz");
        let host = OsBackupHost::new(data.path(), db);
        let done = host
            .back_up(
                &BackupRequest {
                    folder: out.path().to_path_buf(),
                    user_id: None,
                    keep: 1,
                    with_models: false,
                    passphrase: None,
                },
                Arc::default(),
            )
            .unwrap();
        assert!(done.bytes > 0);
        assert!(done.file.starts_with(out.path()));
        assert_eq!(done.removed, ["haruspex-backup-20200101-000000.tar.gz"]);
        assert_eq!(
            names(out.path()),
            [done
                .file
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()]
        );
    }

    #[test]
    fn a_stopped_backup_leaves_nothing_and_removes_nothing() {
        let data = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let db = InstanceDb::open(&data.path().join(super::super::DATABASE)).unwrap();
        touch(out.path(), "haruspex-backup-20200101-000000.tar.gz");
        let host = OsBackupHost::new(data.path(), db);
        let err = host
            .back_up(
                &BackupRequest {
                    folder: out.path().to_path_buf(),
                    user_id: None,
                    keep: 1,
                    with_models: false,
                    passphrase: None,
                },
                Arc::new(AtomicBool::new(true)),
            )
            .unwrap_err();
        assert_eq!(err, super::super::STOPPED);
        assert_eq!(
            names(out.path()),
            ["haruspex-backup-20200101-000000.tar.gz"]
        );
    }
}
