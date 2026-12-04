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

/// Resolve configured email accounts from `SettingsSection::Integrations`.
pub fn configured_email_accounts(db: &crate::db::Database) -> Vec<Value> {
    crate::settings::get_section_value(db, crate::settings::SettingsSection::Integrations)
        .ok()
        .flatten()
        .and_then(|v| {
            v.get("integrations")
                .and_then(|i| i.get("email"))
                .or_else(|| v.get("email"))
                .and_then(|e| e.get("accounts"))
                .and_then(|a| a.as_array())
                .cloned()
        })
        .unwrap_or_default()
}

fn find_email_account(
    db: &crate::db::Database,
    account_hint: Option<&str>,
) -> Result<Value, String> {
    let accounts = configured_email_accounts(db);
    let enabled: Vec<Value> = accounts
        .into_iter()
        .filter(|a| a.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true))
        .collect();
    if enabled.is_empty() {
        return Err(
            "No enabled email accounts configured in Settings → Integrations → Email.".into(),
        );
    }
    if let Some(hint) = account_hint.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = hint.to_ascii_lowercase();
        if let Some(found) = enabled.iter().find(|a| {
            let id = a.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let label = a.get("label").and_then(|v| v.as_str()).unwrap_or("");
            let addr = a.get("emailAddress").and_then(|v| v.as_str()).unwrap_or("");
            id.eq_ignore_ascii_case(hint)
                || label.to_ascii_lowercase().contains(&lower)
                || addr.to_ascii_lowercase().contains(&lower)
        }) {
            return Ok(found.clone());
        }
    }
    Ok(enabled[0].clone())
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
        let Some(db) = ctx.db.as_ref() else {
            return ToolOutput::err("Database unavailable");
        };
        let account = match find_email_account(db, args.get("account").and_then(|v| v.as_str())) {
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
        let Some(db) = ctx.db.as_ref() else {
            return ToolOutput::err("Database unavailable");
        };
        let account = match find_email_account(db, args.get("account").and_then(|v| v.as_str())) {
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
        let Some(db) = ctx.db.as_ref() else {
            return ToolOutput::err("Database unavailable");
        };
        let account = match find_email_account(db, args.get("account").and_then(|v| v.as_str())) {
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

/// Compact email message summarizer reader (`email_summarize_message`).
pub struct EmailSummarizeMessageTool {
    service: Arc<dyn EmailService>,
}

impl EmailSummarizeMessageTool {
    pub fn new(service: Arc<dyn EmailService>) -> Self {
        Self { service }
    }
}

#[async_trait]
impl NativeTool for EmailSummarizeMessageTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "email_summarize_message",
            "Fetch a compact overview (headers and trimmed body excerpt) of a specific email message.",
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
            name: "email_summarize_message".into(),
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
        let Some(db) = ctx.db.as_ref() else {
            return ToolOutput::err("Database unavailable");
        };
        let account = match find_email_account(db, args.get("account").and_then(|v| v.as_str())) {
            Ok(a) => a,
            Err(e) => return ToolOutput::err(e),
        };
        match self.service.read_message(account, message_id).await {
            Ok(body) => {
                let redacted = ctx.redactor.redact(&body);
                ToolOutput::ok(truncate_with_note(&redacted, 6_000).unwrap_or(redacted))
            }
            Err(e) => ToolOutput::err(ctx.redactor.redact(&e)),
        }
    }
}

/// Interactive email draft composer (`email_compose`) — opens user review before sending.
pub struct EmailComposeTool;

#[async_trait]
impl NativeTool for EmailComposeTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "email_compose",
            "Prepare an email draft for the user to review and send. Never sends automatically without explicit user approval.",
            json!({
                "type": "object",
                "properties": {
                    "account": { "type": "string" },
                    "to": { "type": "array", "items": { "type": "string" } },
                    "cc": { "type": "array", "items": { "type": "string" } },
                    "subject": { "type": "string" },
                    "body": { "type": "string" }
                },
                "required": ["to", "subject", "body"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "email_compose".into(),
            family: "email".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let req = crate::tools::delegates::ReviewEditorRequest {
            session_id: ctx.session_id.clone(),
            kind: "email_compose".into(),
            payload: args,
        };
        match ctx
            .interaction
            .open_review_editor(req, ctx.cancel.clone())
            .await
        {
            Ok(resp) if resp.accepted => {
                ToolOutput::ok("Email draft reviewed and accepted by user.")
            }
            Ok(_) => ToolOutput::ok("Email draft was cancelled by the user (not sent)."),
            Err(e) => ToolOutput::err(format!("Error opening email review: {e}")),
        }
    }
}
