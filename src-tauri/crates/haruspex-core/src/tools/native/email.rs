//! Native email service trait and tools (`email_list_recent`, `email_read`) for `haruspex-core`.

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::text_util::truncate_with_note;
use crate::tools::delegates::ToolOutput;
use crate::tools::registry::{NativeTool, ToolDefinition, ToolExecContext, ToolMeta};

/// Compact IMAP message metadata returned by [`EmailService::list_recent`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmailListingSummary {
    pub account_id: String,
    pub message_id: String,
    pub from_name: String,
    pub from_email: String,
    pub subject: String,
    pub date: String,
    pub snippet: String,
}

/// Self-sent inbox candidate returned by [`EmailService::request_scan`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmailRequestCandidate {
    pub handle: String,
    pub message_id: String,
    pub subject: String,
    pub from_address: String,
    pub internal_date_ms: i64,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    /// What the receiving server recorded about the message's sender.
    #[serde(default)]
    pub auth: Option<crate::db::types::AuthResults>,
}

/// Self-addressed in-thread reply payload for [`EmailService::request_reply`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmailReplyRequest {
    pub reply_message_id: String,
    pub request_message_id: String,
    pub references: Vec<String>,
    pub subject: String,
    pub text: String,
    pub html: String,
}

/// Pluggable host email (IMAP/SMTP) service injected into `haruspex-core` by `src-tauri`.
#[async_trait]
pub trait EmailService: Send + Sync {
    async fn list_recent(
        &self,
        account: Value,
        hours: Option<u32>,
        max_results: Option<u32>,
        unseen_only: bool,
        folder: Option<String>,
    ) -> Result<Vec<EmailListingSummary>, String>;

    async fn read_message(&self, account: Value, message_id: &str) -> Result<String, String>;

    async fn request_scan(
        &self,
        _account: Value,
        _phrase: &str,
        _since_ms: i64,
    ) -> Result<Vec<EmailRequestCandidate>, String> {
        Err("Email request scan is not configured in this environment".into())
    }

    async fn request_sent_has(
        &self,
        _account: Value,
        _message_id: &str,
        _phrase: &str,
    ) -> Result<bool, String> {
        Err("Email sent verification is not configured in this environment".into())
    }

    /// Move a request message out of Inbox (`ignored == false` -> Haruspex, `true` -> Ignored).
    /// Returns `Ok(true)` if moved, `Ok(false)` if already gone (claimed elsewhere).
    async fn request_move(
        &self,
        _account: Value,
        _handle: &str,
        _ignored: bool,
    ) -> Result<bool, String> {
        Err("Email request move is not configured in this environment".into())
    }

    async fn request_reply(
        &self,
        _account: Value,
        _reply: EmailReplyRequest,
    ) -> Result<(), String> {
        Err("Email request reply is not configured in this environment".into())
    }

    /// The text of the request at `handle` in the Inbox, with no headers.
    async fn request_body(&self, _account: Value, _handle: &str) -> Result<String, String> {
        Err("Reading an email request is not configured in this environment".into())
    }

    /// Send a camera alert email (`CameraAlert`, as JSON) from `account` to
    /// `to`, with `pictures` (file name, path) attached. Returns its Message-ID.
    async fn camera_alert_send(
        &self,
        _account: Value,
        _to: Vec<String>,
        _alert: Value,
        _pictures: Vec<(String, String)>,
    ) -> Result<String, String> {
        Err("Sending email is not configured in this environment".into())
    }

    /// Whether the reply with this Message-ID has arrived in the account.
    async fn request_reply_seen(
        &self,
        _account: Value,
        _reply_message_id: &str,
    ) -> Result<bool, String> {
        Err("Email reply verification is not configured in this environment".into())
    }
}

/// Headless fallback when no IMAP backend is wired (e.g. unit tests).
pub struct NoopEmailService;

#[async_trait]
impl EmailService for NoopEmailService {
    async fn list_recent(
        &self,
        _account: Value,
        _hours: Option<u32>,
        _max_results: Option<u32>,
        _unseen_only: bool,
        _folder: Option<String>,
    ) -> Result<Vec<EmailListingSummary>, String> {
        Err("Email service is not configured in this environment".into())
    }

    async fn read_message(&self, _account: Value, _message_id: &str) -> Result<String, String> {
        Err("Email service is not configured in this environment".into())
    }
}

/// The field an account carries naming whose secrets its password is
/// among: the server user it was read for (`secrets::owned_key` in the
/// services). Set here, where accounts are read for a user, and never taken
/// from the window: an account without it resolves only the instance's.
pub const SECRET_OWNER: &str = "secretOwner";

/// Mark each of `accounts` as `owner`'s, and only theirs.
pub fn stamp_owner(accounts: &mut [Value], owner: Option<&str>) {
    for account in accounts {
        let Some(object) = account.as_object_mut() else {
            continue;
        };
        match owner {
            Some(id) => {
                object.insert(SECRET_OWNER.into(), Value::String(id.to_string()));
            }
            None => {
                object.remove(SECRET_OWNER);
            }
        }
    }
}

/// `kind`'s accounts (`email` or `dav`) in `SettingsSection::Integrations` as
/// `user` sees it, each marked as `owner`'s.
pub fn configured_accounts(
    db: &crate::db::InstanceDb,
    user: &crate::db::UserDb,
    owner: Option<&str>,
    kind: &str,
) -> Vec<Value> {
    let section = crate::settings::SettingsSection::Integrations;
    let mut accounts = crate::settings::personal::get_section_value_for(db, user, section)
        .ok()
        .flatten()
        .and_then(|v| {
            v.get("integrations")
                .and_then(|i| i.get(kind))
                .or_else(|| v.get(kind))
                .and_then(|e| e.get("accounts"))
                .and_then(|a| a.as_array())
                .cloned()
        })
        .unwrap_or_default();
    stamp_owner(&mut accounts, owner);
    accounts
}

/// The email accounts `user` has configured, each marked as `owner`'s.
pub fn configured_email_accounts(
    db: &crate::db::InstanceDb,
    user: &crate::db::UserDb,
    owner: Option<&str>,
) -> Vec<Value> {
    configured_accounts(db, user, owner, "email")
}

/// `kind`'s accounts (`email` or `dav`) of a turn's user, each marked as
/// theirs.
pub fn turn_accounts(ctx: &ToolExecContext, kind: &str) -> Result<Vec<Value>, String> {
    let db = ctx.db.as_ref().ok_or("Database unavailable")?;
    let user = ctx
        .user_db
        .clone()
        .unwrap_or_else(|| crate::db::UserDb::over(db));
    Ok(configured_accounts(db, &user, ctx.user_id(), kind))
}

fn find_email_account(ctx: &ToolExecContext, account_hint: Option<&str>) -> Result<Value, String> {
    let accounts = turn_accounts(ctx, "email")?;
    let is_on = |a: &Value| a.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
    let enabled: Vec<&Value> = accounts.iter().filter(|a| is_on(a)).collect();
    if enabled.is_empty() {
        return Err(
            "No enabled email accounts configured in Settings → Integrations → Email.".into(),
        );
    }
    let Some(hint) = account_hint.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(enabled[0].clone());
    };
    let lower = hint.to_ascii_lowercase();
    let matches = |a: &Value| {
        let field = |k: &str| a.get(k).and_then(|v| v.as_str()).unwrap_or("");
        field("id").eq_ignore_ascii_case(hint)
            || field("label").to_ascii_lowercase().contains(&lower)
            || field("emailAddress").to_ascii_lowercase().contains(&lower)
    };
    if let Some(found) = enabled.iter().find(|a| matches(a)) {
        return Ok((*found).clone());
    }
    // Answering from another mailbox would pass its mail off as the one
    // asked for, so say what there is and let the model pick or ask.
    let list = enabled
        .iter()
        .map(|a| account_name(a))
        .collect::<Vec<_>>()
        .join("; ");
    let off = accounts
        .iter()
        .find(|a| !is_on(a) && matches(a))
        .map(|a| {
            format!(
                " {} is turned off in Settings → Integrations → Email.",
                account_name(a)
            )
        })
        .unwrap_or_default();
    Err(format!(
        "No enabled email account matches \"{hint}\".{off} Enabled accounts: {list}. \
         Pass one of these as `account`, or leave it out for the first."
    ))
}

/// An account as the model should name it: `Label <address> (id: …)`.
fn account_name(a: &Value) -> String {
    let field = |k: &str| a.get(k).and_then(|v| v.as_str()).unwrap_or("");
    let label = field("label");
    let addr = field("emailAddress");
    let id = field("id");
    match (label.is_empty(), addr.is_empty()) {
        (false, false) => format!("{label} <{addr}> (id: {id})"),
        (false, true) => format!("{label} (id: {id})"),
        (true, false) => format!("<{addr}> (id: {id})"),
        (true, true) => format!("id: {id}"),
    }
}

pub struct EmailListRecentTool {
    service: Arc<dyn EmailService>,
}

impl EmailListRecentTool {
    pub fn new(service: Arc<dyn EmailService>) -> Self {
        Self { service }
    }
}

#[async_trait]
impl NativeTool for EmailListRecentTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "email_list_recent",
            "List recent emails from a configured email account (metadata + snippets).",
            json!({
                "type": "object",
                "properties": {
                    "account": { "type": "string", "description": "Optional account id, label, or email address" },
                    "hours": { "type": "integer", "description": "Lookback window in hours (default 24)" },
                    "max_results": { "type": "integer", "description": "Maximum messages to return (default 25)" },
                    "unseen_only": { "type": "boolean", "description": "Only return unread messages" },
                    "folder": { "type": "string", "description": "Folder name: inbox (default), sent, drafts, trash, junk, archive" }
                }
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "email_list_recent".into(),
            family: "email".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let account = match find_email_account(ctx, args.get("account").and_then(|v| v.as_str())) {
            Ok(a) => a,
            Err(e) => return ToolOutput::err(e),
        };
        let hours = args.get("hours").and_then(|v| v.as_u64()).map(|n| n as u32);
        let max_results = args
            .get("max_results")
            .and_then(|v| v.as_u64())
            .map(|n| n as u32)
            .or(Some(25));
        let unseen_only = args
            .get("unseen_only")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let folder = args
            .get("folder")
            .and_then(|v| v.as_str())
            .map(String::from);

        match self
            .service
            .list_recent(account, hours, max_results, unseen_only, folder)
            .await
        {
            Ok(list) => {
                if list.is_empty() {
                    return ToolOutput::ok("No matching emails found.");
                }
                let mut out = String::new();
                for (i, m) in list.iter().enumerate() {
                    let from = if m.from_name.is_empty() {
                        m.from_email.clone()
                    } else {
                        format!("{} <{}>", m.from_name, m.from_email)
                    };
                    out.push_str(&format!(
                        "{}. [id: {}] {}\n   From: {} | Date: {}\n   {}\n\n",
                        i + 1,
                        m.message_id,
                        m.subject,
                        from,
                        m.date,
                        m.snippet.trim()
                    ));
                }
                let redacted = ctx.redactor.redact(&out);
                ToolOutput::ok(truncate_with_note(&redacted, 16_000).unwrap_or(redacted))
            }
            Err(e) => ToolOutput::err(ctx.redactor.redact(&e)),
        }
    }
}

pub struct EmailReadTool {
    service: Arc<dyn EmailService>,
}

impl EmailReadTool {
    pub fn new(service: Arc<dyn EmailService>) -> Self {
        Self { service }
    }
}

#[async_trait]
impl NativeTool for EmailReadTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "email_read",
            "Read the full body of an email message by its message_id.",
            json!({
                "type": "object",
                "properties": {
                    "message_id": { "type": "string", "description": "Message ID returned by email_list_recent" },
                    "account": { "type": "string", "description": "Optional account id, label, or email address" }
                },
                "required": ["message_id"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "email_read".into(),
            family: "email".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(message_id) = args.get("message_id").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing required argument: message_id");
        };
        let account = match find_email_account(ctx, args.get("account").and_then(|v| v.as_str())) {
            Ok(a) => a,
            Err(e) => return ToolOutput::err(e),
        };
        match self.service.read_message(account, message_id).await {
            Ok(body) => {
                let redacted = ctx.redactor.redact(&body);
                ToolOutput::ok(truncate_with_note(&redacted, 20_000).unwrap_or(redacted))
            }
            Err(e) => ToolOutput::err(ctx.redactor.redact(&e)),
        }
    }
}

/// Full-length email reader (`email_read_full`).
pub struct EmailReadFullTool {
    service: Arc<dyn EmailService>,
}

impl EmailReadFullTool {
    pub fn new(service: Arc<dyn EmailService>) -> Self {
        Self { service }
    }
}

#[async_trait]
impl NativeTool for EmailReadFullTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "email_read_full",
            "Read the complete uncompressed body and headers of an email message by message_id.",
            json!({
                "type": "object",
                "properties": {
                    "account": { "type": "string" },
                    "message_id": { "type": "string" }
                },
                "required": ["message_id"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "email_read_full".into(),
            family: "email".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(message_id) = args.get("message_id").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing required argument: message_id");
        };
        let account = match find_email_account(ctx, args.get("account").and_then(|v| v.as_str())) {
            Ok(a) => a,
            Err(e) => return ToolOutput::err(e),
        };
        match self.service.read_message(account, message_id).await {
            Ok(body) => {
                let redacted = ctx.redactor.redact(&body);
                ToolOutput::ok(truncate_with_note(&redacted, 40_000).unwrap_or(redacted))
            }
            Err(e) => ToolOutput::err(ctx.redactor.redact(&e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::InstanceDb;
    use crate::settings::{put_section_value, SettingsSection};
    use crate::tools::native::fs::tests::ctx_for;
    use serde_json::json;

    fn ctx_with(accounts: Value) -> ToolExecContext {
        let db = Arc::new(InstanceDb::open_in_memory());
        put_section_value(
            &db,
            SettingsSection::Integrations,
            &json!({ "integrations": { "email": { "accounts": accounts } } }),
        )
        .unwrap();
        let mut ctx = ctx_for(std::path::Path::new("."));
        ctx.db = Some(db);
        ctx
    }

    fn accounts() -> Value {
        json!([
            { "id": "a-off", "label": "Old Work", "emailAddress": "old@work.example", "enabled": false },
            { "id": "a-home", "label": "Home", "emailAddress": "me@home.example" },
            { "id": "a-work", "label": "Work", "emailAddress": "me@work.example", "enabled": true }
        ])
    }

    fn found(ctx: &ToolExecContext, hint: Option<&str>) -> String {
        let account = find_email_account(ctx, hint).unwrap();
        account["id"].as_str().unwrap().to_string()
    }

    #[test]
    fn with_no_hint_it_takes_the_first_enabled_account() {
        let ctx = ctx_with(accounts());
        // `enabled` left out counts as on; the disabled one is never picked.
        assert_eq!(found(&ctx, None), "a-home");
        assert_eq!(found(&ctx, Some("   ")), "a-home");
    }

    #[test]
    fn a_hint_matches_an_id_exactly_or_a_label_or_address_in_part() {
        let ctx = ctx_with(accounts());
        assert_eq!(found(&ctx, Some("A-WORK")), "a-work");
        assert_eq!(found(&ctx, Some("wor")), "a-work");
        assert_eq!(found(&ctx, Some("ME@WORK")), "a-work");
        assert_eq!(found(&ctx, Some(" home ")), "a-home");
        // Part of an id is not a match.
        assert!(find_email_account(&ctx, Some("a-w")).is_err());
    }

    #[test]
    fn a_hint_that_matches_nothing_names_the_enabled_accounts() {
        let ctx = ctx_with(accounts());
        let err = find_email_account(&ctx, Some("nobody@else.example")).unwrap_err();
        assert!(err.contains("\"nobody@else.example\""), "{err}");
        assert!(err.contains("Home <me@home.example> (id: a-home)"), "{err}");
        assert!(err.contains("Work <me@work.example> (id: a-work)"), "{err}");
        // A disabled account is neither offered nor said to be off.
        assert!(!err.contains("old@work"), "{err}");
        assert!(!err.contains("turned off"), "{err}");
    }

    #[test]
    fn a_hint_for_a_disabled_account_says_it_is_off() {
        let ctx = ctx_with(accounts());
        for hint in ["a-off", "old@work", "Old Work"] {
            let err = find_email_account(&ctx, Some(hint)).unwrap_err();
            assert!(
                err.contains("Old Work <old@work.example> (id: a-off) is turned off"),
                "{hint}: {err}"
            );
            assert!(err.contains("(id: a-home)"), "{hint}: {err}");
        }
    }

    #[test]
    fn it_marks_the_account_as_the_turn_users() {
        let ctx = ctx_with(accounts());
        let account = find_email_account(&ctx, None).unwrap();
        assert!(account.get(SECRET_OWNER).is_none(), "{account}");
    }

    #[test]
    fn it_refuses_when_no_account_is_enabled() {
        for accounts in [json!([]), json!([{ "id": "x", "enabled": false }])] {
            let err = find_email_account(&ctx_with(accounts), None).unwrap_err();
            assert!(err.contains("Settings → Integrations → Email"), "{err}");
        }
    }

    #[test]
    fn it_refuses_without_a_database() {
        let ctx = ctx_for(std::path::Path::new("."));
        assert_eq!(
            find_email_account(&ctx, None).unwrap_err(),
            "Database unavailable"
        );
    }
}
