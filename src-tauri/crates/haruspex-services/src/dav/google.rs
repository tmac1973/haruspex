//! Google accounts saved before "Sign in with Google" was retired (#1605).
//!
//! Haruspex used to sign every user in with one shared OAuth client and read
//! calendars and contacts over Google's REST APIs. From 1 Feb 2027 Google
//! holds an AI-driven app on one client to a single 5,000-requests-a-day pool
//! per product, shared by every user, MCP servers included. So Google's data
//! now comes through the Google Workspace catalog card, signed in with a
//! client each user makes for their own account.
//!
//! A Google account saved before that stays in the settings, so the user sees
//! it moved and can remove it: it serves nothing ([`MOVED`]), and removing it
//! still revokes its refresh token, which needs no client.

use super::REQUEST_TIMEOUT;
use crate::proxy::{apply_proxy, ProxyConfig};

const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";

/// What a saved Google account answers in place of its calendars and
/// contacts. The window shows it on the account, and the calendar and
/// contacts tools pass it on.
pub const MOVED: &str = "Sign in with Google has moved. Remove this account, then add Google \
     Workspace in Settings → MCP servers → Add from the catalog.";

/// Tell Google to forget a refresh token. Best effort: the token is deleted
/// locally either way, and an already-revoked one is not an error.
pub async fn revoke(refresh_token: &str, proxy: Option<&ProxyConfig>) {
    let Some(http) = http(proxy) else {
        return;
    };
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("token", refresh_token)
        .finish();
    let _ = http
        .post(REVOKE_URL)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await;
}

fn http(proxy: Option<&ProxyConfig>) -> Option<reqwest::Client> {
    apply_proxy(reqwest::Client::builder().timeout(REQUEST_TIMEOUT), proxy)
        .ok()?
        .build()
        .ok()
}

/// Revoke a Google account's access when it is removed.
pub async fn google_sign_out(
    account: super::account::DavAccount,
    proxy: Option<ProxyConfig>,
) -> Result<(), String> {
    if let Ok(token) = account.stored_secret().await {
        revoke(&token, proxy.as_ref()).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::account::DavAccount;

    #[tokio::test]
    async fn a_saved_google_account_says_where_google_went() {
        let account: DavAccount = serde_json::from_value(serde_json::json!({
            "id": "dav-g", "kind": "google", "label": "me@gmail.com", "enabled": true,
            "address": "me@gmail.com", "username": "", "password": "refresh",
            "calendarUrl": null, "contactsUrl": null,
            "hasCalendars": true, "hasContacts": true
        }))
        .unwrap();
        assert!(account.is_google());
        assert_eq!(account.resolved(None).await.unwrap_err(), super::MOVED);
    }
}
