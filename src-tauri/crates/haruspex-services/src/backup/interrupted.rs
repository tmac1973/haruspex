//! What a restore is doing to the data folder, noted in [`RUNNING`] while it
//! works, so one the computer stopped in the middle of is undone by whatever
//! next takes the folder's lock ([`super::lock`]), before a database opens.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The note, in the data folder.
pub const RUNNING: &str = "restore-running.json";

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Running {
    /// The backup being restored.
    pub file: PathBuf,
    /// The folder in the data folder what it replaces is moved into.
    pub previous: String,
    /// What the backup puts in the data folder.
    pub items: Vec<String>,
    /// Everything it replaces is in `previous`, so an item in the data
    /// folder is the backup's. Until then it is the user's own.
    pub unpacking: bool,
}

impl Running {
    pub fn save(&self, data: &Path) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        crate::file_util::write_private_atomic(&data.join(RUNNING), &json)
            .map_err(|e| format!("Can't write {e}"))
    }

    pub fn done(data: &Path) -> Result<(), String> {
        let path = data.join(RUNNING);
        std::fs::remove_file(&path).map_err(|e| format!("Can't remove {}: {e}", path.display()))
    }

    /// Undo the restore: remove what it unpacked, then bring back what it
    /// moved. Returns what couldn't be brought back, which stays in
    /// `previous`. Stopped part way, it can be run again.
    pub fn undo(&mut self, data: &Path) -> Vec<String> {
        if self.unpacking {
            for name in &self.items {
                remove(&data.join(name));
            }
            // From here an item in the data folder is the user's own again.
            self.unpacking = false;
            if let Err(e) = self.save(data) {
                log::warn!("[restore] {e}");
            }
        }
        let previous = data.join(&self.previous);
        let mut stuck = Vec::new();
        let moved = match std::fs::read_dir(&previous) {
            Ok(entries) => entries.flatten().collect(),
            // Nothing had been moved.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                log::error!("[restore] can't read {}: {e}", previous.display());
                stuck.clone_from(&self.items);
                Vec::new()
            }
        };
        for entry in moved {
            let name = entry.file_name();
            if let Err(e) = std::fs::rename(entry.path(), data.join(&name)) {
                let name = name.to_string_lossy().into_owned();
                log::error!("[restore] can't put {name} back: {e}");
                stuck.push(name);
            }
        }
        // Goes only when it is empty.
        let _ = std::fs::remove_dir(&previous);
        if let Err(e) = Self::done(data) {
            log::warn!("[restore] {e}");
        }
        stuck.sort();
        stuck
    }
}

fn remove(path: &Path) {
    let removed = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    match removed {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            log::warn!("[restore] can't remove {}: {e}", path.display());
        }
        _ => {}
    }
}

/// A restore that was stopped in the middle, now undone.
#[derive(Debug)]
pub struct Interrupted {
    /// The backup it was restoring.
    pub file: PathBuf,
    /// What happened, for the user.
    pub message: String,
}

/// Whether a restore was stopped in the middle of its work on `data`, or is
/// at work there now: the folder's lock says which.
pub(super) fn is_noted(data: &Path) -> bool {
    std::fs::symlink_metadata(data.join(RUNNING)).is_ok()
}

/// Undo the restore that was stopped in the middle of its work on `data`,
/// if one was. The caller holds the folder's lock.
pub(super) fn undo(data: &Path) -> Option<Interrupted> {
    if !is_noted(data) {
        return None;
    }
    let noted = std::fs::read(data.join(RUNNING))
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice::<Running>(&b).map_err(|e| e.to_string()));
    let interrupted = match noted {
        Ok(mut running) => {
            let stuck = running.undo(data);
            let message = if stuck.is_empty() {
                "The restore was interrupted, so everything was put back as it was before.".into()
            } else {
                format!(
                    "The restore was interrupted. {}",
                    super::not_put_back(&stuck, &data.join(&running.previous))
                )
            };
            Interrupted {
                file: running.file,
                message,
            }
        }
        Err(e) => {
            log::error!("[restore] can't read {RUNNING}: {e}");
            if let Err(e) = Running::done(data) {
                log::warn!("[restore] {e}");
            }
            Interrupted {
                file: PathBuf::new(),
                message: format!(
                    "A restore was interrupted. What it replaced may be in a \
                     restore-previous folder in {}.",
                    data.display()
                ),
            }
        }
    };
    log::error!("[restore] {}", interrupted.message);
    Some(interrupted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::{lock, staged, DATABASE};

    const PREVIOUS: &str = "restore-previous-20261220-030000";

    fn write(path: PathBuf, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(path: PathBuf) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }

    fn noted(data: &Path, unpacking: bool) {
        Running {
            file: "b.tar.gz".into(),
            previous: PREVIOUS.into(),
            items: [DATABASE, "images", "skills"].map(String::from).into(),
            unpacking,
        }
        .save(data)
        .unwrap();
    }

    #[test]
    fn a_restore_stopped_while_unpacking_is_undone_and_said_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        // The user had no skills; the database hadn't been unpacked yet.
        write(data.join(PREVIOUS).join(DATABASE), "mine");
        write(data.join(PREVIOUS).join("images/a"), "mine");
        write(data.join("images/a"), "backup");
        write(data.join("skills/a"), "backup");
        write(data.join("models/a"), "mine");
        write(staged::downloads(data).join("b.tar.gz"), "fetched");
        noted(data, true);

        let outcome = staged::run_staged(data).unwrap();
        assert_eq!(outcome.file, "b.tar.gz");
        assert!(outcome.error.as_ref().unwrap().contains("interrupted"));
        assert_eq!(staged::take_outcome(data), Some(outcome));
        assert_eq!(read(data.join(DATABASE)).as_deref(), Some("mine"));
        assert_eq!(read(data.join("images/a")).as_deref(), Some("mine"));
        assert_eq!(read(data.join("models/a")).as_deref(), Some("mine"));
        assert!(!data.join("skills").exists());
        assert!(!data.join(PREVIOUS).exists());
        assert!(!staged::downloads(data).exists());
        assert!(staged::run_staged(data).is_none());
    }

    #[test]
    fn a_restore_stopped_while_moving_things_aside_keeps_what_it_hadnt_moved() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        write(data.join(PREVIOUS).join(DATABASE), "mine");
        write(data.join("images/a"), "mine");
        noted(data, false);
        // As a server does before it opens the database.
        let _held = lock(data).unwrap();
        assert_eq!(read(data.join(DATABASE)).as_deref(), Some("mine"));
        assert_eq!(read(data.join("images/a")).as_deref(), Some("mine"));
        assert!(!is_noted(data));
    }

    #[test]
    fn a_restore_at_work_in_another_process_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let _held = lock(data).unwrap();
        write(data.join("images/a"), "backup");
        noted(data, true);
        assert!(lock(data).is_err());
        assert!(staged::run_staged(data).is_none());
        assert_eq!(read(data.join("images/a")).as_deref(), Some("backup"));
        assert!(is_noted(data));
    }
}
