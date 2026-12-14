//! `run_command` outside a terminal for the app: services' `OsCommandHost`
//! with the app's folders, its background processes, and its window to
//! follow a watched command.

use haruspex_core::db::InstanceDb;
use haruspex_services::host_tools::command::OsCommandHost;
use tauri::{AppHandle, Emitter, Manager};

use crate::code_tools::background::{CodeBgManager, BG_WATCH_EVENT};

/// The app's command host. A watch reaches the window only while one is
/// open.
pub fn command_host(app: &AppHandle, db: InstanceDb) -> OsCommandHost {
    let bg = app.state::<CodeBgManager>().inner().clone();
    let window = app.clone();
    OsCommandHost::new(
        db,
        bg,
        crate::code_tools::app_own_dirs(app),
        app.path().home_dir().ok(),
        std::sync::Arc::new(move |event| {
            if window.webview_windows().is_empty() {
                return false;
            }
            if let Err(e) = window.emit(BG_WATCH_EVENT, event) {
                log::warn!("[run_command] the watch was not sent to the window: {e}");
            }
            true
        }),
    )
}
