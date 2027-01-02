//! What the email commands do, for the window's Tauri commands and a
//! browser's (`owner::integrations_rpc`): listing, a reply's start, sending,
//! and stopping a call that takes too long.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tokio::task::AbortHandle;

use super::auth::EmailAccount;
use super::imap_client::{self, ListFilters};
use super::parser::{EmailListing, MailFolder};
use super::provider::saves_sent_copy;
use super::smtp_client::{self, OutgoingMessage, ReplyContext};
use crate::sync_util::LockExt;

fn running() -> &'static Mutex<HashMap<String, AbortHandle>> {
    static RUNNING: OnceLock<Mutex<HashMap<String, AbortHandle>>> = OnceLock::new();
    RUNNING.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Run a call as a task registered under `call_id`, so [`cancel`] can
/// stop it. The IMAP session it holds is dropped with it, never kept: see
/// `imap_client`'s checkout.
pub async fn cancellable<T: Send + 'static>(
    call_id: Option<String>,
    work: impl Future<Output = Result<T, String>> + Send + 'static,
) -> Result<T, String> {
    let task = tokio::spawn(work);
    let lock = || running().lock_or_recover();
    if let Some(id) = &call_id {
        lock().insert(id.clone(), task.abort_handle());
    }
    let out = task.await;
    if let Some(id) = &call_id {
        lock().remove(id);
    }
    match out {
        Ok(r) => r,
        Err(e) if e.is_cancelled() => Err("Cancelled".to_string()),
        Err(e) => Err(format!("The email call failed: {e}")),
    }
}

/// Stop a call. An unknown id has already finished.
pub fn cancel(call_id: &str) {
    if let Some(h) = running().lock_or_recover().remove(call_id) {
        h.abort();
    }
}

/// Which messages to list. `unseen_only` keeps unread mail alone (Home's
/// Important emails card). `folder` is `inbox` (the default), `sent`,
/// `drafts`, `trash`, `junk` or `archive`. `before`, a listed message's
/// handle, lists what is older than it (Home's Inbox, for Show more).
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ListArgs {
    pub hours: Option<u32>,
    pub since_date: Option<String>,
    pub from: Option<String>,
    pub subject_contains: Option<String>,
    pub max_results: Option<u32>,
    pub unseen_only: Option<bool>,
    pub to: Option<String>,
    pub folder: Option<String>,
    pub before: Option<String>,
}

/// Recent messages matching `wanted`: metadata only, no bodies.
pub async fn list_recent(
    account: EmailAccount,
    wanted: ListArgs,
) -> Result<Vec<EmailListing>, String> {
    let folder = match wanted.folder.as_deref().map(str::trim) {
        None | Some("") => MailFolder::Inbox,
        Some(name) => MailFolder::parse(name).ok_or_else(|| {
            format!("Unknown folder {name:?}: use inbox, sent, drafts, trash, junk or archive")
        })?,
    };
    let filters = ListFilters {
        hours: wanted.hours,
        since_date: wanted.since_date,
        from: wanted.from,
        subject_contains: wanted.subject_contains,
        // Enough headroom for a typical inbox-day, most of it noise the
        // model skips; it is told to summarise only 3–5.
        max_results: wanted
            .max_results
            .unwrap_or(imap_client::DEFAULT_MAX_RESULTS),
        to: wanted.to,
        unseen_only: wanted.unseen_only.unwrap_or(false),
        folder,
        before: wanted.before,
    };
    imap_client::list_recent(&account, &filters).await
}

/// The reply to a listed message: recipients, subject, threading headers
/// and the quoted original, read through the bounded full-read path.
pub async fn reply_context(
    account: EmailAccount,
    message_id: String,
) -> Result<ReplyContext, String> {
    let msg = imap_client::fetch_full(&account, &message_id).await?;
    Ok(smtp_client::reply_context(&msg, &account.email_address))
}

/// What a send did.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct SendOutcome {
    /// The new message's Message-ID, without angle brackets.
    pub message_id: String,
    /// Why no copy was saved to Sent, when one could not be. The message
    /// itself was sent.
    #[ts(optional)]
    pub sent_copy_error: Option<String>,
}

/// Send a message the user approved, then file a copy in Sent unless the
/// provider does that itself.
pub async fn send(
    account: &EmailAccount,
    message: &OutgoingMessage,
) -> Result<SendOutcome, String> {
    let sent = smtp_client::send_message(account, message).await?;
    // Sent: its files are done with. A failed send keeps them for a retry.
    super::parts::forget(account.secret_owner.as_deref(), &message.parts);
    let sent_copy_error = if saves_sent_copy(account.provider) {
        None
    } else {
        imap_client::append_sent(account, &sent.raw)
            .await
            .err()
            .map(|e| format!("Sent, but could not save a copy to Sent: {e}"))
    };
    Ok(SendOutcome {
        message_id: sent.message_id,
        sent_copy_error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn is_registered(id: &str) -> bool {
        running().lock().unwrap().contains_key(id)
    }

    #[tokio::test]
    async fn a_finished_call_returns_its_result_and_unregisters() {
        let id = "email-test-finished".to_string();
        let out = cancellable(Some(id.clone()), async { Ok::<_, String>(7) }).await;
        assert_eq!(out, Ok(7));
        assert!(!is_registered(&id));
    }

    #[tokio::test]
    async fn a_failed_call_keeps_its_own_error() {
        let out = cancellable(None, async { Err::<(), _>("login refused".to_string()) }).await;
        assert_eq!(out, Err("login refused".to_string()));
    }

    #[tokio::test]
    async fn cancel_stops_a_running_call_and_reports_cancelled() {
        let id = "email-test-cancel".to_string();
        let call = tokio::spawn(cancellable(Some(id.clone()), async {
            tokio::time::sleep(Duration::from_secs(60)).await;
            Ok::<_, String>(())
        }));
        // Wait for the call to register itself before cancelling it.
        for _ in 0..200 {
            if is_registered(&id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(is_registered(&id));
        cancel(&id);
        let out = tokio::time::timeout(Duration::from_secs(5), call)
            .await
            .expect("the call stopped")
            .unwrap();
        assert_eq!(out, Err("Cancelled".to_string()));
        assert!(!is_registered(&id));
    }

    #[test]
    fn cancelling_an_unknown_call_is_a_no_op() {
        cancel("email-test-never-started");
        assert!(!is_registered("email-test-never-started"));
    }

    #[tokio::test]
    async fn a_panicking_call_becomes_an_error_and_unregisters() {
        let id = "email-test-panic".to_string();
        let out: Result<(), String> =
            cancellable(Some(id.clone()), async { panic!("parser blew up") }).await;
        assert!(out.unwrap_err().starts_with("The email call failed"));
        assert!(!is_registered(&id));
    }
}
