//! Tauri command handlers for the email integration.
//!
//! These are the public entry points the frontend invokes. They are
//! kept deliberately thin — structural validation happens on the
//! `EmailAccount` struct itself, and the real work lives in
//! `imap_client` and `sub_agent`. This file just glues arguments
//! together, dispatches, and normalizes errors into `Result<_, String>`
//! so the TS side can surface them as tool results.
//!
//! Tauri command parameter names use camelCase via serde — to match
//! what `@tauri-apps/api`'s `invoke` sends from JS — and we prefix
//! every handler's fn name with `email_` to stay consistent with the
//! other integrations (`fs_*`, `proxy_*`).

use super::auth::EmailAccount;
use super::imap_client;
use super::parser::{EmailListing, NormalizedMessage};
use super::provider::{EmailProviderPreset, PRESETS};
use super::reader::ReaderMessage;
use super::request_reply::{self, ReplyInput};
use super::requests::{self, MoveOutcome, RequestCandidate, RequestFolder};
use super::smtp_client::{self, OutgoingMessage, ReplyContext};
use super::sub_agent::{self, SummarizerInput};
use super::watch::{EmailWatch, EmailWatchEntry, EmailWatchStatus};
use haruspex_services::email::commands::{self, cancellable, ListArgs, SendOutcome};
pub use haruspex_services::email::service::ImapEmailService;
use serde::Serialize;
use std::collections::HashMap;

/// Stop a call. An unknown id has already finished.
#[tauri::command]
pub fn email_cancel(call_id: String) {
    commands::cancel(&call_id);
}

/// Log the account in afresh next time: it was edited in Settings.
#[tauri::command]
pub fn email_forget_session(account_id: String) {
    imap_client::forget(&account_id);
}

/// Serialized shape of `SummarizerInput` returned to the frontend.
/// Using a distinct `#[derive(Serialize)]` struct (instead of
/// serializing `SummarizerInput` directly) lets Rust keep the
/// business-logic type private and independent from the wire format.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SummarizerInputJson {
    pub subject: String,
    pub from_name: String,
    pub from_email: String,
    pub date: String,
    pub body: String,
}

impl From<SummarizerInput> for SummarizerInputJson {
    fn from(v: SummarizerInput) -> Self {
        Self {
            subject: v.subject,
            from_name: v.from_name,
            from_email: v.from_email,
            date: v.date,
            body: v.body,
        }
    }
}

/// Returns the full list of built-in provider presets so the
/// frontend can render the provider dropdown and auto-fill
/// hostnames/ports when the user picks one.
#[tauri::command]
pub fn email_list_providers() -> Vec<EmailProviderPreset> {
    PRESETS.to_vec()
}

/// Validates credentials by connecting, logging in, and SELECTing
/// INBOX — no FETCH. Fast round-trip, safe to call from the
/// "Test connection" button on the Settings form.
#[tauri::command]
pub async fn email_test_connection(account: EmailAccount) -> Result<(), String> {
    imap_client::test_connection(&account).await
}

/// Messages matching the supplied filters (`ListArgs`), without their bodies.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn email_list_recent(
    account: EmailAccount,
    hours: Option<u32>,
    since_date: Option<String>,
    from: Option<String>,
    subject_contains: Option<String>,
    max_results: Option<u32>,
    unseen_only: Option<bool>,
    to: Option<String>,
    folder: Option<String>,
    before: Option<String>,
    call_id: Option<String>,
) -> Result<Vec<EmailListing>, String> {
    let wanted = ListArgs {
        hours,
        since_date,
        from,
        subject_contains,
        max_results,
        unseen_only,
        to,
        folder,
        before,
    };
    cancellable(call_id, commands::list_recent(account, wanted)).await
}

/// Return the full normalized message for one UID. Backs the
/// `email_read_full` tool (escape hatch for verbatim content).
#[tauri::command]
pub async fn email_read_full(
    account: EmailAccount,
    message_id: String,
    call_id: Option<String>,
) -> Result<NormalizedMessage, String> {
    cancellable(call_id, async move {
        imap_client::fetch_full(&account, &message_id).await
    })
    .await
}

/// One message for Home's email reader: the full view and its HTML part.
/// No tool reads this; the model gets `email_read_full`'s text.
#[tauri::command]
pub async fn email_open(
    account: EmailAccount,
    message_id: String,
    call_id: Option<String>,
) -> Result<ReaderMessage, String> {
    cancellable(call_id, async move {
        imap_client::fetch_for_reader(&account, &message_id).await
    })
    .await
}

/// "Show pictures" in Home's email reader: the message's web pictures as
/// `data:` addresses, by address, fetched through Settings → Network's proxy.
/// A picture that can't be fetched is left out.
#[tauri::command]
pub async fn email_pictures(
    urls: Vec<String>,
    proxy: Option<crate::proxy::ProxyConfig>,
) -> HashMap<String, String> {
    haruspex_services::email::pictures::fetch_pictures(urls, proxy).await
}

/// Fetch a message and return the prepared `SummarizerInput` (body
/// stripped of quotes and truncated to the summarizer cap). The
/// actual LLM call lives in TypeScript so it reuses the existing
/// local-vs-remote inference routing.
#[tauri::command]
pub async fn email_prepare_summary(
    account: EmailAccount,
    message_id: String,
    call_id: Option<String>,
) -> Result<SummarizerInputJson, String> {
    let msg = cancellable(call_id, async move {
        imap_client::fetch_full(&account, &message_id).await
    })
    .await?;
    Ok(sub_agent::prepare(&msg).into())
}

/// Research by email: Inbox messages since `since_ms` from the account to
/// itself with the phrase in the subject. Not yet trusted; see
/// [`email_request_sent_has`].
#[tauri::command]
pub async fn email_request_scan(
    account: EmailAccount,
    phrase: String,
    since_ms: i64,
) -> Result<Vec<RequestCandidate>, String> {
    requests::scan(&account, &phrase, since_ms).await
}

/// Research by email: watch exactly these jobs' inboxes, starting, stopping
/// or restarting watchers to match. A watcher starts its job when a request
/// candidate arrives, and emits `email://watch-status` as its state changes.
///
/// Async so it runs on Tauri's Tokio runtime: the watchers are
/// `tokio::spawn`ed, and a plain command runs on the main thread, which has
/// no runtime.
#[tauri::command]
pub async fn email_watch_set(
    app: tauri::AppHandle,
    watch: tauri::State<'_, EmailWatch>,
    entries: Vec<EmailWatchEntry>,
) -> Result<Vec<EmailWatchStatus>, String> {
    watch.set(&super::watch_host::watch_host(&app), entries);
    Ok(watch.status())
}

/// Research by email: what each inbox watcher is doing.
#[tauri::command]
pub fn email_watch_status(watch: tauri::State<'_, EmailWatch>) -> Vec<EmailWatchStatus> {
    watch.status()
}

/// Research by email: whether the Sent folder holds this request's own copy.
#[tauri::command]
pub async fn email_request_sent_has(
    account: EmailAccount,
    message_id: String,
    phrase: String,
) -> Result<bool, String> {
    requests::sent_has(&account, &message_id, &phrase).await
}

/// Research by email: whether a reply Haruspex sent has arrived.
#[tauri::command]
pub async fn email_request_reply_seen(
    account: EmailAccount,
    reply_message_id: String,
) -> Result<bool, String> {
    requests::reply_seen(&account, &reply_message_id).await
}

/// Research by email: move a request to one of the job's two folders.
/// `gone` when it had already left the Inbox, so another computer has it.
#[tauri::command]
pub async fn email_request_move(
    account: EmailAccount,
    handle: String,
    folder: RequestFolder,
) -> Result<MoveOutcome, String> {
    requests::move_to(&account, &handle, folder).await
}

/// Research by email: send the reply to a request. It goes to the account's
/// own address only, with the Message-ID the job chose, and is not saved to
/// Sent (the account's Inbox gets it).
#[tauri::command]
pub async fn email_request_reply(account: EmailAccount, input: ReplyInput) -> Result<(), String> {
    let id = input.reply_message_id.clone();
    smtp_client::send_built_with_id(&account, &id, |from, message_id| {
        request_reply::build(from, message_id, &input)
    })
    .await?;
    Ok(())
}

/// Move one INBOX message to the account's Trash. Only Home's email card
/// invokes it, after the user confirms; no tool can.
#[tauri::command]
pub async fn email_trash(account: EmailAccount, message_id: String) -> Result<(), String> {
    imap_client::trash_message(&account, &message_id).await
}

/// Mark one Inbox message read: Home's Inbox opened it.
#[tauri::command]
pub async fn email_mark_read(account: EmailAccount, message_id: String) -> Result<(), String> {
    imap_client::mark_read(&account, &message_id).await
}

/// Log in to the account's SMTP server without sending: Settings' check
/// when Allow sending is on.
#[tauri::command]
pub async fn email_test_smtp(account: EmailAccount) -> Result<(), String> {
    smtp_client::test_smtp(&account).await
}

/// Send a message the user approved in the review dialog. Only the dialog's
/// Send button invokes this.
#[tauri::command]
pub async fn email_send(
    account: EmailAccount,
    message: OutgoingMessage,
) -> Result<SendOutcome, String> {
    commands::send(&account, &message).await
}

/// The reply to a listed message: recipients, subject, threading headers
/// and the quoted original, read through the bounded full-read path.
#[tauri::command]
pub async fn email_reply_context(
    account: EmailAccount,
    message_id: String,
    call_id: Option<String>,
) -> Result<ReplyContext, String> {
    cancellable(call_id, commands::reply_context(account, message_id)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarizer_input_json_uses_camel_case_field_names() {
        let v = serde_json::to_value(SummarizerInputJson {
            subject: "s".to_string(),
            from_name: "Ann".to_string(),
            from_email: "ann@example.com".to_string(),
            date: "d".to_string(),
            body: "b".to_string(),
        })
        .unwrap();
        assert_eq!(v["fromName"], "Ann");
        assert_eq!(v["fromEmail"], "ann@example.com");
        assert!(v.get("from_name").is_none());
    }
}
