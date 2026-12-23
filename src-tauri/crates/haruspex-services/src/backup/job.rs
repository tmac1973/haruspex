//! The backup job's host: an archive of the instance ([`super::backup_into`])
//! or of one server user ([`super::user::export_user_into`]) written to the
//! job's target, a folder here, one over SFTP ([`super::sftp`]), an S3
//! bucket ([`super::s3`]) or a Google Drive folder ([`super::drive`]), as
//! `haruspex-backup-<time>.tar.gz`, then the oldest of those beyond the
//! job's `keep` removed. Nothing else in the folder is touched.
//!
//! Saved secrets go in sealed with the job's passphrase, when it has one
//! (`secrets.enc`, as `haruspex-server backup --passphrase-file` writes);
//! without one they are left out.

use haruspex_core::job_backup::{BackupDone, BackupRequest, BackupTarget, JobBackupHost};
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

impl OsBackupHost {
    /// Write the archive `request` asks for into `sink`, making the
    /// database's copy at `scratch`. Its size and how many secrets went in.
    fn write(
        &self,
        request: &BackupRequest,
        sink: Box<dyn super::Sink>,
        scratch: &Path,
        stop: &super::Stop,
    ) -> Result<(u64, Option<usize>), String> {
        let pass = request.passphrase.as_deref();
        let sink: Box<dyn super::Sink> = match (request.encrypt, pass) {
            (true, Some(p)) => Box::new(super::crypt::EncryptSink::new(sink, p)?),
            (true, None) => return Err("Encrypting the whole backup needs a passphrase.".into()),
            (false, _) => sink,
        };
        match &request.user_id {
            None => {
                let (manifest, bytes) = super::backup_into(
                    &self.data,
                    sink,
                    scratch,
                    request.with_models,
                    pass,
                    request.own_run.as_ref(),
                    stop,
                )?;
                Ok((bytes, manifest.secrets))
            }
            Some(id) => {
                let user = self.db.get_user(id)?.ok_or("This user was removed.")?;
                let theirs = match pass {
                    Some(_) => Some(crate::secrets::export_prefixed(&format!("u:{id}:"))?),
                    None => None,
                };
                let (manifest, bytes) = super::user::export_user_into(
                    &self.data,
                    &user,
                    sink,
                    scratch,
                    theirs.as_ref().zip(pass),
                    request
                        .own_run
                        .as_ref()
                        .filter(|r| r.owner.as_deref() == Some(id.as_str()))
                        .map(|r| r.run_id),
                    stop,
                )?;
                Ok((bytes, manifest.secrets))
            }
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
        let now = chrono::Local::now();
        match &request.target {
            BackupTarget::Folder(folder) => {
                let newest = oldest_first(folder)?.pop();
                let name = free_name(now, request.encrypt, newest.as_deref(), |n| {
                    std::fs::symlink_metadata(folder.join(n)).is_ok()
                });
                let file = folder.join(&name);
                let sink = Box::new(super::FileSink::create(&file)?);
                let scratch = super::scratch_in(&self.data);
                let (bytes, secrets) = self.write(request, sink, &scratch, &stop)?;
                // A stop that came after the archive was finished still leaves
                // the older backups alone.
                if stop.stopped() {
                    let _ = std::fs::remove_file(&file);
                    return Err(super::STOPPED.into());
                }
                let removed = prune(folder, request.keep)?;
                Ok(BackupDone {
                    file,
                    place: None,
                    bytes,
                    secrets,
                    removed,
                })
            }
            BackupTarget::Sftp(target) => {
                let run = super::sftp::SftpRun::open(target)?;
                let newest = run.newest()?;
                let name = free_name(now, request.encrypt, newest.as_deref(), |n| run.exists(n));
                let sink = Box::new(run.create(&name)?);
                let scratch = super::scratch_in(&self.data);
                let (bytes, secrets) = self.write(request, sink, &scratch, &stop)?;
                if stop.stopped() {
                    return Err(super::STOPPED.into());
                }
                let removed = run.prune(request.keep)?;
                Ok(BackupDone {
                    file: PathBuf::from(run.path(&name)),
                    place: Some(target.place()),
                    bytes,
                    secrets,
                    removed,
                })
            }
            BackupTarget::S3(target) => {
                let proxy = crate::proxy::network_proxy(&self.db);
                let run = super::s3::S3Run::open(target, proxy.as_ref())?;
                let name = free_name(now, request.encrypt, run.newest(), |n| run.exists(n));
                let sink = Box::new(run.create(&name)?);
                let scratch = super::scratch_in(&self.data);
                let (bytes, secrets) = self.write(request, sink, &scratch, &stop)?;
                if stop.stopped() {
                    return Err(super::STOPPED.into());
                }
                let removed = run.prune(request.keep)?;
                Ok(BackupDone {
                    file: PathBuf::from(run.key(&name)),
                    place: Some(target.place()),
                    bytes,
                    secrets,
                    removed,
                })
            }
            BackupTarget::Drive(target) => {
                let proxy = crate::proxy::network_proxy(&self.db);
                let drive = super::drive::Drive::new(target, proxy.as_ref())?;
                self.to_drive(request, target, drive, &stop, now)
            }
        }
    }
}

impl OsBackupHost {
    /// A backup into `drive`'s folder for `target`, then Keep's trashing.
    fn to_drive(
        &self,
        request: &BackupRequest,
        target: &haruspex_core::job_backup::DriveTarget,
        drive: super::drive::Drive,
        stop: &super::Stop,
        now: chrono::DateTime<chrono::Local>,
    ) -> Result<BackupDone, String> {
        let run = super::drive::DriveRun::open_with(drive)?;
        let name = free_name(now, request.encrypt, run.newest(), |n| run.exists(n));
        let sink = Box::new(run.create(&name)?);
        let scratch = super::scratch_in(&self.data);
        let (bytes, secrets) = self.write(request, sink, &scratch, stop)?;
        if stop.stopped() {
            return Err(super::STOPPED.into());
        }
        let removed = run.prune(request.keep)?;
        Ok(BackupDone {
            file: PathBuf::from(&name),
            place: Some(target.place()),
            bytes,
            secrets,
            removed,
        })
    }

    /// [`JobBackupHost::back_up`] to a Drive target, with Google at `google`.
    #[cfg(test)]
    pub(super) fn back_up_to_drive_at(
        &self,
        request: &BackupRequest,
        stop: Arc<AtomicBool>,
        google: super::drive::Google,
    ) -> Result<BackupDone, String> {
        let BackupTarget::Drive(target) = &request.target else {
            return Err("not a Drive backup".into());
        };
        let drive = super::drive::Drive::at(target, None, google)?;
        self.to_drive(
            request,
            target,
            drive,
            &super::Stop::on(stop),
            chrono::Local::now(),
        )
    }
}

/// `haruspex-backup-<time>.tar.gz`, `.tar.gz.enc` when `encrypted`, with
/// `-2`, `-3`… after the time when `taken` says one by that name, either
/// way, is there already.
///
/// Names sort by time, and Keep goes by them. When the clock has gone back
/// since the `newest` backup there (another time zone, the end of summer
/// time), this one takes that one's time and the next number, so it still
/// sorts last.
fn free_name(
    now: chrono::DateTime<chrono::Local>,
    encrypted: bool,
    newest: Option<&str>,
    taken: impl Fn(&str) -> bool,
) -> String {
    let mut stamp = now.format("%Y%m%d-%H%M%S").to_string();
    let enc = super::crypt::SUFFIX;
    let mut n = 1;
    if let Some((last, number)) = newest.map(sort_key) {
        if last >= stamp {
            stamp = last;
            n = number.saturating_add(1);
        }
    }
    loop {
        let plain = match n {
            1 => format!("{PREFIX}{stamp}{SUFFIX}"),
            _ => format!("{PREFIX}{stamp}-{n}{SUFFIX}"),
        };
        let sealed = format!("{plain}{enc}");
        if !taken(&plain) && !taken(&sealed) {
            return if encrypted { sealed } else { plain };
        }
        n += 1;
    }
}

/// The time and `-n` in one of the job's names, with or without `.enc`.
fn stamp_of(name: &str) -> Option<&str> {
    let rest = name.strip_prefix(PREFIX)?;
    let rest = rest.strip_suffix(super::crypt::SUFFIX).unwrap_or(rest);
    rest.strip_suffix(SUFFIX)
}

/// When the backup named `name` was made, from its name (RFC 3339, this
/// computer's time zone), for one whose manifest can't be read.
pub(super) fn made_at(name: &str) -> Option<String> {
    use chrono::TimeZone;
    let stamp = stamp_of(name)?.get(..15)?;
    let naive = chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%d-%H%M%S").ok()?;
    chrono::Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|t| t.to_rfc3339())
}

/// Whether `name` is one the job wrote: the prefix, a time, the suffix
/// (and `.enc` after it for an encrypted one).
pub(super) fn is_ours(name: &str) -> bool {
    stamp_of(name).is_some_and(|stamp| {
        let mut parts = stamp.splitn(3, '-');
        let date = parts.next().unwrap_or_default();
        let time = parts.next().unwrap_or_default();
        let digits = |s: &str, len| s.len() == len && s.bytes().all(|b| b.is_ascii_digit());
        digits(date, 8) && digits(time, 6) && parts.next().is_none_or(|n| n.parse::<u32>().is_ok())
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

/// The names of the job's backups in `folder`, oldest first.
fn oldest_first(folder: &Path) -> Result<Vec<String>, String> {
    let names = std::fs::read_dir(folder)
        .map_err(|e| format!("Can't read {}: {e}", folder.display()))?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    Ok(oldest_first_of(names))
}

/// The job's backups among `names`, oldest first: by time, then by `-n`.
pub(super) fn oldest_first_of(names: Vec<String>) -> Vec<String> {
    let mut ours: Vec<(String, (String, u32))> = names
        .into_iter()
        .filter(|name| is_ours(name))
        .map(|name| {
            let key = sort_key(&name);
            (name, key)
        })
        .collect();
    ours.sort_by(|a, b| a.1.cmp(&b.1));
    ours.into_iter().map(|(name, _)| name).collect()
}

/// A backup's time, then its `-n`, for sorting oldest first.
fn sort_key(name: &str) -> (String, u32) {
    let stamp = stamp_of(name).unwrap_or_default();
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
        assert!(is_ours("haruspex-backup-20261220-030000.tar.gz.enc"));
        assert!(is_ours("haruspex-backup-20261220-030000-3.tar.gz.enc"));
        assert!(!is_ours(
            "haruspex-backup-20261220-030000.tar.gz.enc.partial"
        ));
        assert!(!is_ours("haruspex-backup-20261220-030000.enc"));
    }

    #[test]
    fn an_encrypted_backup_sorts_and_dates_by_its_name() {
        assert_eq!(
            oldest_first_of(vec![
                "haruspex-backup-20261220-030000.tar.gz.enc".into(),
                "haruspex-backup-20261219-030000.tar.gz".into(),
                "haruspex-backup-20261220-030000-2.tar.gz".into(),
            ]),
            [
                "haruspex-backup-20261219-030000.tar.gz",
                "haruspex-backup-20261220-030000.tar.gz.enc",
                "haruspex-backup-20261220-030000-2.tar.gz",
            ]
        );
        let made = made_at("haruspex-backup-20261220-030000-2.tar.gz.enc").unwrap();
        assert!(made.starts_with("2026-12-20T03:00:00"), "{made}");
        assert_eq!(made_at("photos.tar.gz"), None);
        // A plain and an encrypted backup never share a time and number.
        let now = chrono::Local
            .with_ymd_and_hms(2026, 12, 20, 3, 0, 0)
            .unwrap();
        let taken = |n: &str| n == "haruspex-backup-20261220-030000.tar.gz";
        assert_eq!(
            free_name(now, true, None, taken),
            "haruspex-backup-20261220-030000-2.tar.gz.enc"
        );
    }

    #[test]
    fn encrypting_needs_the_passphrase() {
        let data = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let db = InstanceDb::open(&data.path().join(super::super::DATABASE)).unwrap();
        let host = OsBackupHost::new(data.path(), db);
        let err = host
            .back_up(
                &BackupRequest {
                    target: BackupTarget::Folder(out.path().to_path_buf()),
                    user_id: None,
                    keep: 1,
                    with_models: false,
                    passphrase: None,
                    encrypt: true,
                    own_run: None,
                },
                Arc::default(),
            )
            .unwrap_err();
        assert!(err.contains("needs a passphrase"), "{err}");
        assert!(names(out.path()).is_empty());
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
        let taken = |n: &str| dir.path().join(n).exists();
        assert_eq!(
            free_name(now, false, None, taken),
            "haruspex-backup-20261220-030000.tar.gz"
        );
        touch(dir.path(), "haruspex-backup-20261220-030000.tar.gz");
        assert_eq!(
            free_name(now, false, None, taken),
            "haruspex-backup-20261220-030000-2.tar.gz"
        );
    }

    #[test]
    fn a_backup_made_after_the_clock_went_back_is_still_the_newest() {
        let now = chrono::Local
            .with_ymd_and_hms(2026, 10, 25, 2, 15, 0)
            .unwrap();
        for (newest, expect) in [
            ("20261025-024500", "20261025-024500-2"),
            ("20261025-024500-9", "20261025-024500-10"),
            ("20261025-021500", "20261025-021500-2"),
            ("20261025-021459-3", "20261025-021500"),
        ] {
            let newest = format!("{PREFIX}{newest}{SUFFIX}");
            let name = free_name(now, false, Some(&newest), |_| false);
            assert_eq!(name, format!("{PREFIX}{expect}{SUFFIX}"));
            assert_eq!(
                oldest_first_of(vec![name.clone(), newest]).pop(),
                Some(name)
            );
        }
    }

    #[test]
    fn keep_never_removes_the_backup_just_made() {
        let data = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let db = InstanceDb::open(&data.path().join(super::super::DATABASE)).unwrap();
        // Made before the clock went back.
        let ahead = chrono::Local::now() + chrono::TimeDelta::hours(9);
        let older = free_name(ahead, false, None, |_| false);
        touch(out.path(), &older);
        let done = OsBackupHost::new(data.path(), db)
            .back_up(
                &BackupRequest {
                    target: BackupTarget::Folder(out.path().to_path_buf()),
                    user_id: None,
                    keep: 1,
                    with_models: false,
                    passphrase: None,
                    encrypt: false,
                    own_run: None,
                },
                Arc::default(),
            )
            .unwrap();
        assert!(done.file.is_file());
        assert_eq!(done.removed, [older]);
    }

    /// Notes what is in `folder` at every write.
    struct Watch {
        folder: PathBuf,
        seen: Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>,
    }

    impl std::io::Write for Watch {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.seen.lock().unwrap().extend(names(&self.folder));
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl super::super::Sink for Watch {
        fn commit(self: Box<Self>) -> Result<u64, String> {
            Ok(0)
        }
    }

    #[test]
    fn the_databases_copy_waits_in_the_data_folder_and_goes() {
        let data = tempfile::tempdir().unwrap();
        InstanceDb::open(&data.path().join(super::super::DATABASE)).unwrap();
        let seen = Arc::default();
        let watch = Watch {
            folder: data.path().to_path_buf(),
            seen: Arc::clone(&seen),
        };
        let scratch = super::super::scratch_in(data.path());
        assert_ne!(scratch, super::super::scratch_in(data.path()));
        let name = scratch.file_name().unwrap().to_str().unwrap().to_string();
        assert!(super::super::left_out(&name, false));
        let never = super::super::Stop::never();
        super::super::backup_into(
            data.path(),
            Box::new(watch),
            &scratch,
            false,
            None,
            None,
            &never,
        )
        .unwrap();
        assert!(seen.lock().unwrap().contains(&name));
        assert!(!scratch.exists());
    }

    #[test]
    fn an_encrypted_backup_puts_nothing_readable_in_the_folder() {
        let data = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let db = InstanceDb::open(&data.path().join(super::super::DATABASE)).unwrap();
        // Enough that the backup lasts while the folder is watched.
        std::fs::create_dir_all(data.path().join("images")).unwrap();
        let noise: Vec<u8> = (0..2_000_000u32)
            .flat_map(|i| i.wrapping_mul(2_654_435_761).to_le_bytes())
            .collect();
        std::fs::write(data.path().join("images/a"), noise).unwrap();
        let host = OsBackupHost::new(data.path(), db);
        let folder = out.path().to_path_buf();
        let seen = std::thread::scope(|s| {
            let job = s.spawn(|| {
                host.back_up(
                    &BackupRequest {
                        target: BackupTarget::Folder(folder.clone()),
                        user_id: None,
                        keep: 1,
                        with_models: false,
                        passphrase: Some("pw".into()),
                        encrypt: true,
                        own_run: None,
                    },
                    Arc::default(),
                )
                .unwrap()
            });
            let mut seen = std::collections::BTreeSet::new();
            while !job.is_finished() {
                seen.extend(names(&folder));
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            job.join().unwrap();
            seen
        });
        assert!(seen.iter().any(|n| n.ends_with(".enc.partial")), "{seen:?}");
        assert!(!seen.iter().any(|n| n.contains(".db")), "{seen:?}");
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
                    target: BackupTarget::Folder(out.path().to_path_buf()),
                    user_id: None,
                    keep: 1,
                    with_models: false,
                    passphrase: None,
                    encrypt: false,
                    own_run: None,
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
                    target: BackupTarget::Folder(out.path().to_path_buf()),
                    user_id: None,
                    keep: 1,
                    with_models: false,
                    passphrase: None,
                    encrypt: false,
                    own_run: None,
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
