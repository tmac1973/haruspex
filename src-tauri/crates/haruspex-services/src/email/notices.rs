//! Notices by email: a server's job notices, gathered into digests by
//! [`haruspex_core::notify::Batched`] and mailed to the address its
//! administrator set, from one of an admin's email accounts.
//!
//! Like camera alerts, the mail is built here from fixed parts: the subject
//! says how many notices it carries, the recipient is the one address the
//! server was started with, and the notices only ever reach the body.

use haruspex_core::notify::{Digest, DigestSender};
use haruspex_core::scope::UserScopes;
use lettre::message::header::{ContentTransferEncoding, ContentType};
use lettre::message::{Body, Mailbox, Message, SinglePart};
use serde_json::Value;

use super::auth::EmailAccount;
use super::smtp_client;

/// Sends digests from an admin's email account to one address.
pub struct NoticeMail {
    scopes: UserScopes,
    /// Which account: its id, address or label. None for the first with
    /// Allow sending on.
    account: Option<String>,
    to: Mailbox,
}

impl NoticeMail {
    /// `to` must be an address; the account is looked up at each send, so
    /// one added or changed in Settings → Integrations → Email counts from
    /// the next digest.
    pub fn new(scopes: UserScopes, account: Option<String>, to: &str) -> Result<Self, String> {
        Ok(NoticeMail {
            scopes,
            account: account.filter(|a| !a.trim().is_empty()),
            to: recipient(to)?,
        })
    }

    /// Every admin's email accounts, each marked with whose secrets it
    /// uses. On a server with no users, the instance's own.
    fn admin_accounts(scopes: &UserScopes) -> Vec<Value> {
        let db = scopes.instance();
        let admins: Vec<String> = db
            .list_users()
            .unwrap_or_default()
            .into_iter()
            .filter(|u| u.admin)
            .map(|u| u.id)
            .collect();
        let owners = if admins.is_empty() {
            vec![scopes.local()]
        } else {
            admins
                .iter()
                .filter_map(|id| scopes.get(Some(id)).ok())
                .collect()
        };
        owners
            .iter()
            .flat_map(|scope| {
                haruspex_core::tools::native::email::configured_email_accounts(
                    db,
                    &scope.db,
                    scope.user_id(),
                )
            })
            .collect()
    }
}

#[async_trait::async_trait]
impl DigestSender for NoticeMail {
    fn describe(&self) -> String {
        format!("email to {}", self.to.email)
    }

    async fn send(&self, digest: Digest) -> Result<(), String> {
        let scopes = self.scopes.clone();
        let accounts = tokio::task::spawn_blocking(move || Self::admin_accounts(&scopes))
            .await
            .map_err(|e| format!("The email accounts couldn't be read: {e}"))?;
        let account = pick_account(&accounts, self.account.as_deref())?;
        let date = chrono::Local::now();
        smtp_client::send_built(&account, |from, message_id| {
            build(from, &self.to, &digest, message_id, &date)
        })
        .await?;
        Ok(())
    }
}

/// The address notices go to, checked.
pub fn recipient(to: &str) -> Result<Mailbox, String> {
    to.trim()
        .parse::<Mailbox>()
        .map_err(|_| format!("{to:?} is not an email address"))
}

/// The account to send from: enabled, with Allow sending on, and `wanted`
/// by id, address or label when it's given.
pub fn pick_account(accounts: &[Value], wanted: Option<&str>) -> Result<EmailAccount, String> {
    let usable = accounts
        .iter()
        .filter_map(|a| serde_json::from_value::<EmailAccount>(a.clone()).ok())
        .filter(|a| a.enabled && a.send_enabled);
    let found = match wanted.map(str::trim) {
        None => usable.into_iter().next(),
        Some(w) => usable.into_iter().find(|a| {
            a.id == w || a.email_address.eq_ignore_ascii_case(w) || a.label.eq_ignore_ascii_case(w)
        }),
    };
    found.ok_or_else(|| match wanted {
        None => "No admin email account has Allow sending on (Settings → Integrations → Email)"
            .to_string(),
        Some(w) => format!(
            "No admin email account {w:?} with Allow sending on (Settings → Integrations → Email)"
        ),
    })
}

/// The subject: the notice's title when there is one, else the count.
pub fn subject(digest: &Digest) -> String {
    let total = digest.notices.len() + digest.dropped;
    let text = match (digest.notices.as_slice(), total) {
        ([one], 1) => format!("Haruspex: {}", one.title),
        _ => format!("Haruspex: {total} notices"),
    };
    text.replace(['\r', '\n'], " ")
}

const FOOTER: &str = "—\nSent by haruspex-server. Its notify-email-to option sets where these go.";

/// The body: each notice with its local time, oldest first.
pub fn text(digest: &Digest) -> String {
    let mut out = String::new();
    for n in &digest.notices {
        let at = chrono::DateTime::from_timestamp_millis(n.at_ms)
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        out.push_str(&format!("{at}  {}\n", n.title));
        if !n.body.trim().is_empty() {
            out.push_str(n.body.trim());
            out.push('\n');
        }
        out.push('\n');
    }
    if digest.dropped > 0 {
        out.push_str(&format!(
            "…and {} more, not kept. The server's log has them all.\n\n",
            digest.dropped
        ));
    }
    out.push_str(FOOTER);
    out
}

/// The whole email.
pub fn build(
    from: &str,
    to: &Mailbox,
    digest: &Digest,
    message_id: &str,
    date: &chrono::DateTime<chrono::Local>,
) -> Result<Message, String> {
    let from: Mailbox = from
        .trim()
        .parse()
        .map_err(|e| format!("From address {from:?} is not valid: {e}"))?;
    let body = Body::new_with_encoding(text(digest), ContentTransferEncoding::QuotedPrintable)
        .map_err(|_| "The notices' text could not be encoded".to_string())?;
    Message::builder()
        .from(from)
        .to(to.clone())
        .subject(subject(digest))
        .date(std::time::SystemTime::from(*date))
        .message_id(Some(format!("<{message_id}>")))
        .singlepart(
            SinglePart::builder()
                .header(ContentType::TEXT_PLAIN)
                .body(body),
        )
        .map_err(|e| format!("The notices' email could not be built: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::notify::Notice;
    use serde_json::json;

    fn account(id: &str, address: &str, send: bool) -> Value {
        json!({
            "id": id,
            "label": format!("{id} label"),
            "enabled": true,
            "sendEnabled": send,
            "provider": "custom",
            "emailAddress": address,
            "password": "pw",
            "imapHost": "imap.example.com",
            "imapPort": 993,
            "imapTls": "implicit",
            "smtpHost": "smtp.example.com",
            "smtpPort": 465,
            "smtpTls": "implicit"
        })
    }

    fn notice(title: &str, body: &str) -> Notice {
        Notice {
            title: title.into(),
            body: body.into(),
            at_ms: 1_765_800_000_000,
        }
    }

    #[test]
    fn the_account_must_have_sending_on_and_match_when_named() {
        let accounts = [
            account("a", "quiet@example.com", false),
            account("b", "admin@example.com", true),
            account("c", "ops@example.com", true),
        ];
        assert_eq!(pick_account(&accounts, None).unwrap().id, "b");
        assert_eq!(
            pick_account(&accounts, Some("OPS@example.com")).unwrap().id,
            "c"
        );
        assert_eq!(pick_account(&accounts, Some("c label")).unwrap().id, "c");
        assert_eq!(pick_account(&accounts, Some("c")).unwrap().id, "c");
        let err = pick_account(&accounts, Some("a")).unwrap_err();
        assert!(err.contains("Allow sending"), "{err}");
        assert!(pick_account(&[], None).is_err());
    }

    #[test]
    fn one_notice_is_its_own_subject_and_more_are_counted() {
        let one = Digest {
            notices: vec![notice("Job finished: Daily news\r\nBcc: x@y", "")],
            dropped: 0,
        };
        assert_eq!(
            subject(&one),
            "Haruspex: Job finished: Daily news  Bcc: x@y"
        );
        let many = Digest {
            notices: vec![notice("a", ""), notice("b", "")],
            dropped: 3,
        };
        assert_eq!(subject(&many), "Haruspex: 5 notices");
    }

    #[test]
    fn the_body_lists_each_notice_and_what_was_not_kept() {
        let d = Digest {
            notices: vec![
                notice("Job failed", "The model was down."),
                notice("Done", ""),
            ],
            dropped: 2,
        };
        let t = text(&d);
        assert!(t.contains("Job failed\nThe model was down.\n"), "{t}");
        assert!(t.contains("  Done\n"), "{t}");
        assert!(t.contains("and 2 more"), "{t}");
        assert!(t.ends_with(FOOTER));
    }

    #[test]
    fn the_email_goes_only_to_the_configured_address() {
        let to = recipient(" admin@example.com ").unwrap();
        let d = Digest {
            notices: vec![notice("Done", "ok")],
            dropped: 0,
        };
        let m = build(
            "bot@example.com",
            &to,
            &d,
            "id@example.com",
            &chrono::Local::now(),
        )
        .unwrap();
        let raw = String::from_utf8(m.formatted()).unwrap();
        assert!(raw.contains("To: admin@example.com"), "{raw}");
        assert!(raw.contains("From: bot@example.com"), "{raw}");
        assert!(raw.contains("Subject: Haruspex: Done"), "{raw}");
        assert!(recipient("not an address").is_err());
    }
}
