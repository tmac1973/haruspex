//! Settings → Integrations for a browser (`host_rpc.rs`): email accounts'
//! presets and checks, calendar discovery, and removing a Google account
//! saved before Sign in with Google was retired.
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
use haruspex_core::rpc_args::{parse, to_json};

/// The commands this module answers.
pub const COMMANDS: &[&str] = &[
    "email_list_providers",
    "email_forget_session",
    "email_test_connection",
    "email_test_smtp",
    "dav_discover_collections",
    "google_sign_out",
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

/// `account` as the caller may use it: their own passwords, never another's.
fn own_email(caller: &HostRpcCaller, mut account: EmailAccount) -> EmailAccount {
    account.secret_owner = caller.user_id.clone();
    account
}

fn own_dav(caller: &HostRpcCaller, mut account: DavAccount) -> DavAccount {
    account.secret_owner = caller.user_id.clone();
    account
}

/// Run `cmd`, one of [`COMMANDS`].
pub async fn call(
    cmd: &str,
    args: Value,
    caller: &HostRpcCaller,
    proxy: Option<ProxyConfig>,
) -> Result<Value, String> {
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
        "google_sign_out" => {
            let a: DavAccountArg = parse(args)?;
            google::google_sign_out(own_dav(caller, a.account), proxy).await?;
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
            ..Default::default()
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
    async fn the_presets_need_no_account() {
        let presets = call("email_list_providers", json!({}), &caller(None), None)
            .await
            .unwrap();
        assert!(presets.as_array().is_some_and(|p| !p.is_empty()));
    }

    #[test]
    fn every_command_has_an_arm() {
        let src = include_str!("integrations_rpc.rs");
        let body = src.split("pub async fn call(").nth(1).unwrap();
        for cmd in COMMANDS {
            assert!(body.contains(&format!("\"{cmd}\" =>")), "{cmd}");
        }
    }
}
