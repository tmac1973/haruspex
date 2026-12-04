//! The app's side of a core Code turn's writes (`haruspex_core::code::turn_writes`):
//! the same folder leases, saved files and change notices a turn run in a
//! window uses, so the two exclude each other and Rewind works after either.

use std::path::Path;

use async_trait::async_trait;
use haruspex_core::code::CodeWriteHost;
use tauri::{AppHandle, Manager};

use super::checkpoints::{record_after, save_before};
use super::folders::{self, CodeFolders};
use crate::db::Database;

/// The owner a turn names when no window started it. It lives as long as
/// the app does.
const CORE_OWNER: &str = "core";

pub struct AppCodeWriteHost {
    app: AppHandle,
}

impl AppCodeWriteHost {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }

    /// Run `work` with the database, off the async threads.
    async fn with_db(&self, work: impl FnOnce(&Database) + Send + 'static) {
        let app = self.app.clone();
        let done =
            tauri::async_runtime::spawn_blocking(move || work(&app.state::<Database>())).await;
        if let Err(e) = done {
            log::warn!("[code] a file checkpoint task failed: {e}");
        }
    }
}

#[async_trait]
impl CodeWriteHost for AppCodeWriteHost {
    async fn take_folder(
        &self,
        folder: &Path,
        session_id: &str,
        title: &str,
        owner: &str,
    ) -> Result<(), String> {
        let app = &self.app;
        app.state::<CodeFolders>().take(
            &folders::key(&folder.to_string_lossy(), None),
            session_id,
            title,
            owner,
            |label| label == CORE_OWNER || app.get_webview_window(label).is_some(),
        )
    }

    async fn release_folder(&self, session_id: &str) {
        self.app.state::<CodeFolders>().release(session_id);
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
        let app = self.app.clone();
        let (folder, session, title, files) = (
            folders::key(&folder.to_string_lossy(), None),
            session_id.to_string(),
            title.to_string(),
            files.to_vec(),
        );
        self.with_db(move |db| {
            let recorded = app.state::<CodeFolders>().record(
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
