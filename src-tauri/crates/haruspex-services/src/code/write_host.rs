//! The host side of a core Code turn's writes (`haruspex_core::code::turn_writes`):
//! the same folder leases, saved files and change notices a turn run in a
//! window uses, so the two exclude each other and Rewind works after either.

use std::path::Path;

use async_trait::async_trait;
use haruspex_core::code::CodeWriteHost;
use std::sync::Arc;

use super::checkpoints::{record_after, save_before};
use super::folders::{self, CodeFolders};
use crate::db::Database;

/// The owner a turn names when no window started it. It lives as long as
/// the process does.
const CORE_OWNER: &str = "core";

/// Whether a lease's owner (a window's label) is still there, so a lease a
/// closed window held can be taken.
pub type OwnerAlive = Arc<dyn Fn(&str) -> bool + Send + Sync>;

pub struct OsCodeWriteHost {
    db: Database,
    folders: CodeFolders,
    owner_alive: OwnerAlive,
}

impl OsCodeWriteHost {
    /// `owner_alive` answers for any owner but core's own; a binary with no
    /// windows passes one that says no.
    pub fn new(db: Database, folders: CodeFolders, owner_alive: OwnerAlive) -> Self {
        Self {
            db,
            folders,
            owner_alive,
        }
    }

    /// Run `work` with the database, off the async threads.
    async fn with_db(&self, work: impl FnOnce(&Database) + Send + 'static) {
        let db = self.db.clone();
        let done = tokio::task::spawn_blocking(move || work(&db)).await;
        if let Err(e) = done {
            log::warn!("[code] a file checkpoint task failed: {e}");
        }
    }
}

#[async_trait]
impl CodeWriteHost for OsCodeWriteHost {
    async fn take_folder(
        &self,
        folder: &Path,
        session_id: &str,
        title: &str,
        owner: &str,
    ) -> Result<(), String> {
        let alive = &self.owner_alive;
        self.folders.take(
            &folders::key(&folder.to_string_lossy(), None),
            session_id,
            title,
            owner,
            |label| label == CORE_OWNER || alive(label),
        )
    }

    async fn release_folder(&self, session_id: &str) {
        self.folders.release(session_id);
    }

    async fn save_before(&self, session_id: &str, turn_at: i64, folder: &Path, paths: &[String]) {
        let (session, workdir, paths) = (
            session_id.to_string(),
            folder.to_string_lossy().into_owned(),
            paths.to_vec(),
        );
        self.with_db(move |db| save_before(db, &session, turn_at, &workdir, &paths))
            .await;
    }

    async fn note_after(&self, session_id: &str, turn_at: i64, folder: &Path, paths: &[String]) {
        let (session, workdir, paths) = (
            session_id.to_string(),
            folder.to_string_lossy().into_owned(),
            paths.to_vec(),
        );
        self.with_db(move |db| record_after(db, &session, turn_at, &workdir, &paths))
            .await;
    }

    async fn record_changed(&self, folder: &Path, session_id: &str, title: &str, files: &[String]) {
        let folders = self.folders.clone();
        let (folder, session, title, files) = (
            folders::key(&folder.to_string_lossy(), None),
            session_id.to_string(),
            title.to_string(),
            files.to_vec(),
        );
        self.with_db(move |db| {
            let recorded = folders.record(
                db,
                &folder,
                &session,
                &title,
                files,
                crate::time_util::now_ms(),
            );
            if let Err(e) = recorded {
                log::warn!("[code] recording changed files failed: {e}");
            }
        })
        .await;
    }
}
