//! `haruspex_services::dav::google`, with its Tauri commands.

pub use haruspex_services::dav::google::*;

use crate::proxy::ProxyConfig;

/// Whether this build can sign in to Google at all.
#[tauri::command]
pub fn google_sign_in_available() -> bool {
    haruspex_services::dav::google::google_sign_in_available()
}

/// Sign a calendar account in to Google and keep its refresh token.
#[tauri::command]
pub async fn google_sign_in(
    account_id: String,
    proxy: Option<ProxyConfig>,
) -> Result<GoogleSignIn, String> {
    haruspex_services::dav::google::google_sign_in(account_id, proxy).await
}

/// Revoke a Google account's access when it is removed.
#[tauri::command]
pub async fn google_sign_out(
    account: super::account::DavAccount,
    proxy: Option<ProxyConfig>,
) -> Result<(), String> {
    haruspex_services::dav::google::google_sign_out(account, proxy).await
}
