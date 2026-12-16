//! Cameras live in `haruspex_services::camera`; this adds their Tauri
//! commands and the watchers' host.

pub use haruspex_services::camera::*;

pub mod commands;

use std::sync::Arc;
use tauri::{Emitter, Manager};

/// The database, data folder, whisper and window events the app's camera
/// watchers run on.
pub fn watcher_host(app: &tauri::AppHandle) -> watcher::WatcherHost {
    let events = app.clone();
    watcher::WatcherHost {
        db: app.state::<crate::db::InstanceDb>().inner().clone(),
        data_dir: crate::app_paths::data_dir(app).ok(),
        transcriber: crate::video::transcriber(app),
        emit: Arc::new(move |event: &str, payload: serde_json::Value| {
            let _ = events.emit(event, payload);
        }),
    }
}
