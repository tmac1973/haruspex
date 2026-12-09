//! The secret store lives in `haruspex-services` (see its `secrets` module),
//! so a server with no window keeps secrets the same way. This module
//! re-exports it under its old path and adds the window's commands.

pub use haruspex_services::secrets::*;

/// Read a secret the webview itself needs. Refused for every other kind.
#[tauri::command]
pub async fn secret_get(key: String) -> Result<Option<String>, String> {
    webview_get(key).await
}

/// Whether secrets can be kept somewhere that lasts on this machine.
#[tauri::command]
pub async fn secret_available() -> bool {
    available().await
}

/// Where secrets go on this machine: `"keychain"`, `"file"` or `"none"`.
#[tauri::command]
pub async fn secret_store_kind() -> &'static str {
    store_kind().await
}

/// Store a secret.
#[tauri::command]
pub async fn secret_set(key: String, value: String) -> Result<(), String> {
    webview_set(key, value).await
}

/// Delete a secret. One that is not there is already deleted.
#[tauri::command]
pub async fn secret_delete(key: String) -> Result<(), String> {
    webview_delete(key).await
}
