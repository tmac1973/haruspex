//! Settings → Integrations for a browser (`host_rpc.rs`): email accounts'
//! presets and checks, calendar discovery, and Sign in with Google.
//!
//! The accounts come from the browser, as the form holds them, but what they
//! may read is the caller's: email and calendar accounts are each user's own
//! on a server with users (`settings::personal`), so every account is read
//! with the caller as its secret owner, whatever the browser sent. A user's
//! `passwordRef` then reaches only their own passwords, and on a server with
//! no users the instance's, as in the window.
//!
//! Calls go through Settings → Network's proxy as stored, never one the
//! browser names.

use serde::Deserialize;
use serde_json::Value;

use haruspex_core::http_api::HostRpcCaller;

use crate::dav::account::DavAccount;
use crate::dav::google;
use crate::email::auth::EmailAccount;
use crate::proxy::ProxyConfig;

/// The commands this module answers.
pub const COMMANDS: &[&str] = &[
    "email_list_providers",
    "email_forget_session",
    "email_test_connection",
    "email_test_smtp",
    "dav_discover_collections",
    "google_sign_in_available",
    "google_sign_out",
    "google_browser_sign_in_start",
    "google_browser_sign_in_wait",
    "google_browser_sign_in_cancel",
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmailAccountArg {
    account: EmailAccount,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountId {
    account_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DavAccountArg {
    account: DavAccount,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BrowserSignIn {
    account_id: String,
    /// The browser's `location.origin`, where a Web client redirects to.
    origin: String,
}

/// `account` as the caller may use it: their own passwords, never another's.
fn own_email(caller: &HostRpcCaller, mut account: EmailAccount) -> EmailAccount {
    account.secret_owner = caller.user_id.clone();
    account
}

fn own_dav(caller: &HostRpcCaller, mut account: DavAccount) -> DavAccount {
    account.secret_owner = caller.user_id.clone();
    account
}

fn parse<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| format!("Invalid RPC arguments: {e}"))
}

fn to_json<T: serde::Serialize>(v: T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

/// Run `cmd`, one of [`COMMANDS`].
pub async fn call(
    cmd: &str,
    args: Value,
    caller: &HostRpcCaller,
    proxy: Option<ProxyConfig>,
) -> Result<Value, String> {
    let owner = caller.user_id.as_deref();
    match cmd {
        "email_list_providers" => to_json(crate::email::provider::PRESETS),
        "email_forget_session" => {
            let a: AccountId = parse(args)?;
            crate::email::imap_client::forget(&a.account_id);
            Ok(Value::Null)
        }
        "email_test_connection" => {
            let a: EmailAccountArg = parse(args)?;
            crate::email::imap_client::test_connection(&own_email(caller, a.account)).await?;
            Ok(Value::Null)
        }
        "email_test_smtp" => {
            let a: EmailAccountArg = parse(args)?;
            crate::email::smtp_client::test_smtp(&own_email(caller, a.account)).await?;
            Ok(Value::Null)
        }
        "dav_discover_collections" => {
            let a: DavAccountArg = parse(args)?;
            to_json(
                crate::dav::commands::dav_discover_collections(own_dav(caller, a.account), proxy)
                    .await?,
            )
        }
        "google_sign_in_available" => to_json(google::google_sign_in_available()),
        "google_sign_out" => {
            let a: DavAccountArg = parse(args)?;
            google::google_sign_out(own_dav(caller, a.account), proxy).await?;
            Ok(Value::Null)
        }
        "google_browser_sign_in_start" => {
            let a: BrowserSignIn = parse(args)?;
            to_json(
                google::browser_sign_in_start(
                    a.account_id,
                    a.origin,
                    caller.user_id.clone(),
                    proxy,
                )
                .await?,
            )
        }
        "google_browser_sign_in_wait" => {
            let a: AccountId = parse(args)?;
            to_json(google::browser_sign_in_wait(&a.account_id, owner).await?)
        }
        "google_browser_sign_in_cancel" => {
            let a: AccountId = parse(args)?;
            google::browser_sign_in_cancel(&a.account_id, owner);
            Ok(Value::Null)
        }
        other => Err(format!("Not an integrations command: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn caller(user: Option<&str>) -> HostRpcCaller {
        HostRpcCaller {
            user_id: user.map(str::to_string),
            admin: false,
        }
    }

    #[test]
    fn an_account_reads_the_callers_passwords_whatever_the_browser_sent() {
        let email: EmailAccount = serde_json::from_value(json!({
            "id": "acc-1", "label": "Work", "enabled": true, "sendEnabled": false,
            "provider": "custom", "emailAddress": "a@example.com", "password": "",
            "passwordRef": "email:acc-1", "secretOwner": "someone-else",
            "imapHost": "imap.example.com", "imapPort": 993, "imapTls": "implicit",
            "smtpHost": "smtp.example.com", "smtpPort": 465, "smtpTls": "implicit"
        }))
        .unwrap();
        assert_eq!(
            own_email(&caller(Some("ann")), email.clone())
                .secret_owner
                .as_deref(),
            Some("ann")
        );
        assert_eq!(own_email(&caller(None), email).secret_owner, None);

        let dav: DavAccount = serde_json::from_value(json!({
            "id": "dav-1", "kind": "dav", "label": "Cal", "enabled": true,
            "address": "https://dav.example.com", "username": "a", "password": "",
            "passwordRef": "dav:dav-1", "secretOwner": "someone-else",
            "calendarUrl": null, "contactsUrl": null,
            "hasCalendars": null, "hasContacts": null
        }))
        .unwrap();
        assert_eq!(
            own_dav(&caller(Some("bob")), dav).secret_owner.as_deref(),
            Some("bob")
        );
    }

    #[tokio::test]
    async fn the_presets_and_availability_need_no_account() {
        let presets = call("email_list_providers", json!({}), &caller(None), None)
            .await
            .unwrap();
        assert!(presets.as_array().is_some_and(|p| !p.is_empty()));
        let available = call("google_sign_in_available", json!({}), &caller(None), None)
            .await
            .unwrap();
        assert!(available.is_boolean());
    }

    #[test]
    fn every_command_has_an_arm() {
        let src = include_str!("integrations_rpc.rs");
        let body = src.split("pub async fn call(").nth(1).unwrap();
        for cmd in COMMANDS {
            assert!(body.contains(&format!("\"{cmd}\" =>")), "{cmd}");
        }
    }

    #[tokio::test]
    async fn waiting_on_no_sign_in_says_to_start_again() {
        let err = call(
            "google_browser_sign_in_wait",
            json!({ "accountId": "dav-none" }),
            &caller(Some("ann")),
            None,
        )
        .await
        .unwrap_err();
        assert!(err.contains("Start it again"), "{err}");
    }
}
