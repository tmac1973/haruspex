pub use haruspex_services::code::checkpoints::*;

use crate::db::UserDb;
use tauri::Manager;

/// `f` on the desktop's user's tables, off the async threads.
async fn on_db<T: Send + 'static>(
    app: tauri::AppHandle,
    f: impl FnOnce(&UserDb) -> T + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || f(&app.state::<UserDb>()))
        .await
        .map_err(|e| format!("checkpoint task panicked: {e}"))
}

/// Save the files a write may change, before it runs (see [`save_before`]).
#[tauri::command]
pub async fn code_checkpoint_before(
    app: tauri::AppHandle,
    session_id: String,
    turn_at: i64,
    workdir: String,
    paths: Vec<String>,
) -> Result<(), String> {
    on_db(app, move |db| {
        save_before(db, &session_id, turn_at, &workdir, &paths)
    })
    .await
}

/// Note what the files hold after a write (see [`record_after`]).
#[tauri::command]
pub async fn code_checkpoint_after(
    app: tauri::AppHandle,
    session_id: String,
    turn_at: i64,
    workdir: String,
    paths: Vec<String>,
) -> Result<(), String> {
    on_db(app, move |db| {
        record_after(db, &session_id, turn_at, &workdir, &paths)
    })
    .await
}

/// What rewinding to message `at` would do to the files (see [`plan`]).
#[tauri::command]
pub async fn code_checkpoint_plan(
    app: tauri::AppHandle,
    session_id: String,
    at: i64,
    workdir: String,
) -> Result<Vec<RewindFile>, String> {
    on_db(app, move |db| plan(db, &session_id, at, &workdir)).await?
}

/// Put the files back and forget the cut turns' checkpoints (see [`rewind`]).
#[tauri::command]
pub async fn code_checkpoint_rewind(
    app: tauri::AppHandle,
    session_id: String,
    at: i64,
    workdir: String,
    restore: bool,
    overwrite: Vec<String>,
) -> Result<RewindReport, String> {
    on_db(app, move |db| {
        rewind(db, &session_id, at, &workdir, restore, &overwrite)
    })
    .await?
}
