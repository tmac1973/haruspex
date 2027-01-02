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
//! Home's cards and the Review email dialog name a saved account by its id
//! instead, and it is used as it is stored: a page can't turn on Allow
//! sending, or send a saved password to another server.
//!
//! Calls go through Settings → Network's proxy as stored, never one the
//! browser names.

use serde::Deserialize;
use serde_json::Value;

use haruspex_core::http_api::HostRpcCaller;

use crate::dav::account::DavAccount;
use crate::dav::google;
use crate::email::auth::EmailAccount;
use crate::email::commands::{self, cancellable, ListArgs};
use crate::email::imap_client;
use crate::email::smtp_client::OutgoingMessage;
use crate::proxy::ProxyConfig;
use haruspex_core::db::{InstanceDb, UserDb};
use haruspex_core::rpc_args::{parse, to_json};
use haruspex_core::tools::native::email::configured_accounts;

/// The commands this module answers.
pub const COMMANDS: &[&str] = &[
    "email_list_providers",
    "email_forget_session",
    "email_test_connection",
    "email_test_smtp",
    "dav_discover_collections",
    "google_sign_out",
    "email_list_recent",
    "email_open",
    "email_reply_context",
    "email_pictures",
    "email_cancel",
    "email_mark_read",
    "email_trash",
    "email_send",
    "email_part_drop",
    "dav_list_events",
    "dav_contact_addresses",
    "weather_fetch",
];

/// What a call runs on.
pub struct On<'a> {
    pub db: &'a InstanceDb,
    /// The caller's own file.
    pub user: &'a UserDb,
    pub caller: &'a HostRpcCaller,
    /// Settings → Network's proxy, as stored.
    pub proxy: Option<ProxyConfig>,
}

impl On<'_> {
    /// The caller's saved accounts of `kind` that are on.
    fn saved(&self, kind: &str) -> Vec<Value> {
        let owner = self.caller.user_id.as_deref();
        configured_accounts(self.db, self.user, owner, kind)
            .into_iter()
            .filter(|a| a.get("enabled").and_then(Value::as_bool) == Some(true))
            .collect()
    }

    /// The caller's email account `id`, as saved.
    fn email(&self, id: &str) -> Result<EmailAccount, String> {
        self.saved("email")
            .into_iter()
            .filter_map(|a| serde_json::from_value::<EmailAccount>(a).ok())
            .find(|a| a.id == id)
            .ok_or_else(|| "That email account isn't in Settings → Integrations.".to_string())
    }

    /// Those of the caller's calendar and contacts accounts `named`, as saved.
    fn dav(&self, named: &[AccountRef]) -> Vec<DavAccount> {
        self.saved("dav")
            .into_iter()
            .filter_map(|a| serde_json::from_value::<DavAccount>(a).ok())
            .filter(|a| named.iter().any(|n| n.id == a.id))
            .collect()
    }

    /// A call's id, for its caller alone to cancel.
    fn call_id(&self, id: &str) -> String {
        format!("{}/{id}", self.caller.user_id.as_deref().unwrap_or(""))
    }
}

/// A saved account as a page names it. The rest of what it sends is ignored.
#[derive(Deserialize)]
struct AccountRef {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MessageArg {
    account: AccountRef,
    message_id: String,
    #[serde(default)]
    call_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListArg {
    account: AccountRef,
    #[serde(default)]
    call_id: Option<String>,
    #[serde(flatten)]
    wanted: ListArgs,
}

#[derive(Deserialize)]
struct SendArg {
    account: AccountRef,
    message: OutgoingMessage,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CallIdArg {
    call_id: String,
}

#[derive(Deserialize)]
struct Urls {
    urls: Vec<String>,
}

#[derive(Deserialize)]
struct Url {
    url: String,
}

#[derive(Deserialize)]
struct Ids {
    ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventsArg {
    accounts: Vec<AccountRef>,
    #[serde(default)]
    start: Option<String>,
    #[serde(default)]
    end: Option<String>,
    #[serde(default)]
    calendar: Option<String>,
    #[serde(default)]
    time_zone: Option<String>,
}

#[derive(Deserialize)]
struct AccountsArg {
    accounts: Vec<AccountRef>,
}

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
pub async fn call(cmd: &str, args: Value, on: On<'_>) -> Result<Value, String> {
    let (caller, proxy) = (on.caller, on.proxy.clone());
    match cmd {
        "email_list_providers" => to_json(crate::email::provider::PRESETS),
        "email_forget_session" => {
            let a: AccountId = parse(args)?;
            imap_client::forget(&a.account_id);
            Ok(Value::Null)
        }
        "email_test_connection" => {
            let a: EmailAccountArg = parse(args)?;
            imap_client::test_connection(&own_email(caller, a.account)).await?;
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
        "email_list_recent" => {
            let a: ListArg = parse(args)?;
            let id = a.call_id.map(|id| on.call_id(&id));
            let account = on.email(&a.account.id)?;
            to_json(cancellable(id, commands::list_recent(account, a.wanted)).await?)
        }
        "email_open" => {
            let a: MessageArg = parse(args)?;
            let id = a.call_id.map(|id| on.call_id(&id));
            let account = on.email(&a.account.id)?;
            let open = async move { imap_client::fetch_for_reader(&account, &a.message_id).await };
            to_json(cancellable(id, open).await?)
        }
        "email_reply_context" => {
            let a: MessageArg = parse(args)?;
            let id = a.call_id.map(|id| on.call_id(&id));
            let account = on.email(&a.account.id)?;
            to_json(cancellable(id, commands::reply_context(account, a.message_id)).await?)
        }
        "email_pictures" => {
            let a: Urls = parse(args)?;
            to_json(crate::email::pictures::fetch_pictures(a.urls, proxy).await)
        }
        "email_cancel" => {
            let a: CallIdArg = parse(args)?;
            commands::cancel(&on.call_id(&a.call_id));
            Ok(Value::Null)
        }
        "email_mark_read" => {
            let a: MessageArg = parse(args)?;
            imap_client::mark_read(&on.email(&a.account.id)?, &a.message_id).await?;
            Ok(Value::Null)
        }
        "email_trash" => {
            let a: MessageArg = parse(args)?;
            imap_client::trash_message(&on.email(&a.account.id)?, &a.message_id).await?;
            Ok(Value::Null)
        }
        "email_send" => {
            let a: SendArg = parse(args)?;
            to_json(commands::send(&on.email(&a.account.id)?, &a.message).await?)
        }
        "email_part_drop" => {
            let a: Ids = parse(args)?;
            crate::email::parts::drop_ids(caller.user_id.as_deref(), &a.ids);
            Ok(Value::Null)
        }
        "dav_list_events" => {
            let a: EventsArg = parse(args)?;
            let accounts = on.dav(&a.accounts);
            to_json(
                crate::dav::commands::dav_list_events(
                    accounts,
                    a.start,
                    a.end,
                    a.calendar,
                    a.time_zone,
                    proxy,
                )
                .await?,
            )
        }
        "dav_contact_addresses" => {
            let a: AccountsArg = parse(args)?;
            to_json(
                crate::dav::contact_book::dav_contact_addresses(on.dav(&a.accounts), proxy).await?,
            )
        }
        "weather_fetch" => {
            let a: Url = parse(args)?;
            to_json(crate::weather::fetch(&a.url, proxy.as_ref()).await?)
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

    fn on<'a>(db: &'a InstanceDb, user: &'a UserDb, caller: &'a HostRpcCaller) -> On<'a> {
        On {
            db,
            user,
            caller,
            proxy: None,
        }
    }

    /// A page names an account; what it says about it doesn't count.
    #[tokio::test]
    async fn a_named_account_is_used_as_it_is_saved() {
        let email = |id: &str, enabled: bool| {
            json!({
                "id": id, "label": "Work", "enabled": enabled, "sendEnabled": false,
                "provider": "custom", "emailAddress": "a@example.com", "password": "",
                "passwordRef": "email:acc-1",
                "imapHost": "imap.example.com", "imapPort": 993, "imapTls": "implicit",
                "smtpHost": "smtp.example.com", "smtpPort": 465, "smtpTls": "implicit"
            })
        };
        let db = InstanceDb::open_in_memory();
        haruspex_core::settings::put_section_value(
            &db,
            haruspex_core::settings::SettingsSection::Integrations,
            &json!({ "integrations": {
                "email": { "accounts": [email("acc-1", true), email("acc-off", false)] },
                "dav": { "accounts": [{
                    "id": "dav-1", "kind": "dav", "label": "Cal", "enabled": true,
                    "address": "https://dav.example.com", "username": "a", "password": "",
                    "passwordRef": "dav:dav-1", "calendarUrl": null, "contactsUrl": null,
                    "hasCalendars": null, "hasContacts": null
                }] }
            } }),
        )
        .unwrap();
        let user = db.user();
        let caller = caller(None);

        let saved = on(&db, &user, &caller).email("acc-1").unwrap();
        assert_eq!(saved.imap_host, "imap.example.com");
        assert!(on(&db, &user, &caller).email("acc-off").is_err());
        assert!(on(&db, &user, &caller).email("other").is_err());

        // Sending is off in Settings, whatever the page says.
        let mut claimed = email("acc-1", true);
        claimed["sendEnabled"] = json!(true);
        claimed["smtpHost"] = json!("127.0.0.1");
        let message = json!({ "to": ["b@example.com"], "subject": "s", "body": "b" });
        let sent = call(
            "email_send",
            json!({ "account": claimed, "message": message }),
            on(&db, &user, &caller),
        )
        .await;
        assert!(sent.unwrap_err().contains("Allow sending"));

        let named = [
            AccountRef { id: "dav-1".into() },
            AccountRef { id: "x".into() },
        ];
        let dav = on(&db, &user, &caller).dav(&named);
        assert_eq!(dav.len(), 1);
        assert_eq!(dav[0].address, "https://dav.example.com");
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
        let db = InstanceDb::open_in_memory();
        let user = db.user();
        let caller = caller(None);
        let presets = call("email_list_providers", json!({}), on(&db, &user, &caller))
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
