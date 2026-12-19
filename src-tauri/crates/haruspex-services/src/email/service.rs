//! The email tools' service: core's `EmailService` over IMAP and SMTP.

use super::auth::EmailAccount;
use super::imap_client::{self, ListFilters};
use super::parser::MailFolder;
use super::request_reply::{self, ReplyInput};
use super::requests::{self, MoveOutcome, RequestFolder};
use super::smtp_client;

/// IMAP adapter implementing `haruspex_core::tools::native::email::EmailService`.
pub struct ImapEmailService {
    /// Sends a camera alert email. The app sets it at startup: this module
    /// must not depend on the camera module, which depends on it.
    pub alert_sender: Option<AlertSender>,
}

/// Account, addresses, the alert as JSON, and pictures as (file name, path);
/// the sent email's Message-ID.
pub type AlertSender =
    fn(
        EmailAccount,
        Vec<String>,
        serde_json::Value,
        Vec<(String, String)>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>>;

#[async_trait::async_trait]
impl haruspex_core::tools::native::email::EmailService for ImapEmailService {
    async fn camera_alert_send(
        &self,
        account: serde_json::Value,
        to: Vec<String>,
        alert: serde_json::Value,
        pictures: Vec<(String, String)>,
    ) -> Result<String, String> {
        let account: EmailAccount =
            serde_json::from_value(account).map_err(|e| format!("Invalid account: {e}"))?;
        let send = self
            .alert_sender
            .ok_or("Sending camera alerts is not set up here.")?;
        send(account, to, alert, pictures).await
    }

    async fn list_recent(
        &self,
        account: serde_json::Value,
        hours: Option<u32>,
        max_results: Option<u32>,
        unseen_only: bool,
        folder: Option<String>,
    ) -> Result<Vec<haruspex_core::tools::native::email::EmailListingSummary>, String> {
        let acct: EmailAccount = serde_json::from_value(account)
            .map_err(|e| format!("Invalid email account settings: {e}"))?;
        let folder = match folder.as_deref().map(str::trim) {
            None | Some("") => MailFolder::Inbox,
            Some(name) => MailFolder::parse(name).ok_or_else(|| {
                format!("Unknown folder {name:?}: use inbox, sent, drafts, trash, junk or archive")
            })?,
        };
        let filters = ListFilters {
            hours,
            since_date: None,
            from: None,
            subject_contains: None,
            max_results: max_results.unwrap_or(imap_client::DEFAULT_MAX_RESULTS),
            to: None,
            unseen_only,
            folder,
            before: None,
        };
        let listed = imap_client::list_recent(&acct, &filters).await?;
        Ok(listed
            .into_iter()
            .map(
                |l| haruspex_core::tools::native::email::EmailListingSummary {
                    account_id: l.account_id,
                    message_id: l.message_id,
                    from_name: l.from_name,
                    from_email: l.from_email,
                    subject: l.subject,
                    date: l.date,
                    snippet: l.snippet,
                },
            )
            .collect())
    }

    async fn read_message(
        &self,
        account: serde_json::Value,
        message_id: &str,
    ) -> Result<String, String> {
        let acct: EmailAccount = serde_json::from_value(account)
            .map_err(|e| format!("Invalid email account settings: {e}"))?;
        let msg = imap_client::fetch_full(&acct, message_id).await?;
        Ok(format!(
            "Subject: {}\nFrom: {} <{}>\nDate: {}\n\n{}",
            msg.subject, msg.from_name, msg.from_email, msg.date, msg.body
        ))
    }

    async fn request_scan(
        &self,
        account: serde_json::Value,
        phrase: &str,
        since_ms: i64,
    ) -> Result<Vec<haruspex_core::tools::native::email::EmailRequestCandidate>, String> {
        let acct: EmailAccount = serde_json::from_value(account)
            .map_err(|e| format!("Invalid email account settings: {e}"))?;
        let hits = requests::scan(&acct, phrase, since_ms).await?;
        Ok(hits
            .into_iter()
            .map(
                |c| haruspex_core::tools::native::email::EmailRequestCandidate {
                    handle: c.handle,
                    message_id: c.message_id,
                    subject: c.subject,
                    from_address: c.from_address,
                    internal_date_ms: c.internal_date_ms,
                    in_reply_to: c.in_reply_to,
                    references: c.references,
                    auth: Some(c.auth),
                },
            )
            .collect())
    }

    async fn request_sent_has(
        &self,
        account: serde_json::Value,
        message_id: &str,
        phrase: &str,
    ) -> Result<bool, String> {
        let acct: EmailAccount = serde_json::from_value(account)
            .map_err(|e| format!("Invalid email account settings: {e}"))?;
        requests::sent_has(&acct, message_id, phrase).await
    }

    async fn request_move(
        &self,
        account: serde_json::Value,
        handle: &str,
        ignored: bool,
    ) -> Result<bool, String> {
        let acct: EmailAccount = serde_json::from_value(account)
            .map_err(|e| format!("Invalid email account settings: {e}"))?;
        let folder = if ignored {
            RequestFolder::Ignored
        } else {
            RequestFolder::Haruspex
        };
        let outcome = requests::move_to(&acct, handle, folder).await?;
        Ok(matches!(outcome, MoveOutcome::Moved))
    }

    async fn request_reply(
        &self,
        account: serde_json::Value,
        reply: haruspex_core::tools::native::email::EmailReplyRequest,
    ) -> Result<(), String> {
        let acct: EmailAccount = serde_json::from_value(account)
            .map_err(|e| format!("Invalid email account settings: {e}"))?;
        let input = ReplyInput {
            reply_message_id: reply.reply_message_id.clone(),
            request_message_id: reply.request_message_id,
            references: reply.references,
            subject: reply.subject,
            text: reply.text,
            html: reply.html,
        };
        smtp_client::send_built_with_id(&acct, &reply.reply_message_id, |from, message_id| {
            request_reply::build(from, message_id, &input)
        })
        .await?;
        Ok(())
    }

    async fn request_body(
        &self,
        account: serde_json::Value,
        handle: &str,
    ) -> Result<String, String> {
        let acct: EmailAccount = serde_json::from_value(account)
            .map_err(|e| format!("Invalid email account settings: {e}"))?;
        Ok(imap_client::fetch_full(&acct, handle).await?.body)
    }

    async fn request_reply_seen(
        &self,
        account: serde_json::Value,
        reply_message_id: &str,
    ) -> Result<bool, String> {
        let acct: EmailAccount = serde_json::from_value(account)
            .map_err(|e| format!("Invalid email account settings: {e}"))?;
        requests::reply_seen(&acct, reply_message_id).await
    }
}
