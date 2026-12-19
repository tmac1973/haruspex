//! `haruspex_services::dav::google`'s Tauri command.

use crate::proxy::ProxyConfig;

/// Revoke a Google account's access when it is removed.
#[tauri::command]
pub async fn google_sign_out(
    account: super::account::DavAccount,
    proxy: Option<ProxyConfig>,
) -> Result<(), String> {
    haruspex_services::dav::google::google_sign_out(account, proxy).await
}
