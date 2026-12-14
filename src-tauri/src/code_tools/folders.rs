pub use haruspex_services::code::folders::*;

use tauri::Manager;

/// Take the writer lease on `folder` for `session_id`. Returns `None` when
/// it is ours, else the title of the session that is writing there.
#[tauri::command]
pub fn code_lease_take(
    window: tauri::Window,
    state: tauri::State<'_, CodeFolders>,
    folder: String,
    wsl_distro: Option<String>,
    session_id: String,
    title: String,
) -> Option<String> {
    let app = window.app_handle();
    state
        .take(
            &key(&folder, wsl_distro.as_deref()),
            &session_id,
            &title,
            window.label(),
            |label| app.get_webview_window(label).is_some(),
        )
        .err()
}

#[tauri::command]
pub fn code_lease_release(state: tauri::State<'_, CodeFolders>, session_id: String) {
    state.release(&session_id);
}

/// Record the files a turn wrote, for other sessions in the folder.
#[tauri::command]
pub async fn code_notice_record(
    app: tauri::AppHandle,
    folder: String,
    wsl_distro: Option<String>,
    session_id: String,
    title: String,
    files: Vec<String>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let db = app.state::<haruspex_core::db::UserDb>();
        app.state::<CodeFolders>().record(
            &db,
            &key(&folder, wsl_distro.as_deref()),
            &session_id,
            &title,
            files,
            crate::time_util::now_ms(),
        )
    })
    .await
    .map_err(|e| format!("notice task panicked: {e}"))?
}

/// Other sessions' changes in the folder since `since` (ms; 0 for all).
#[tauri::command]
pub async fn code_notices_take(
    app: tauri::AppHandle,
    folder: String,
    wsl_distro: Option<String>,
    session_id: String,
    since: i64,
) -> Result<FileNotices, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let db = app.state::<haruspex_core::db::UserDb>();
        app.state::<CodeFolders>().take_notices(
            &db,
            &key(&folder, wsl_distro.as_deref()),
            &session_id,
            since,
            crate::time_util::now_ms(),
        )
    })
    .await
    .map_err(|e| format!("notice task panicked: {e}"))?
}

/// Whether a session's folder is still there (a folder, not a file), on the
/// host or inside `wsl_distro`.
#[tauri::command]
pub async fn code_folder_exists(path: String, wsl_distro: Option<String>) -> bool {
    super::wsl::folder_exists(wsl_distro.as_deref(), &path).await
}
