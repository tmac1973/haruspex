//! `email_digest`: the job behind Home's Important emails card. Two stages.
//!
//! - Fetch (no model): list each chosen account's unread INBOX mail from the
//!   last `hours`.
//! - Pick: one model turn chooses the messages that fit the user's rule, by
//!   id, each with a short reason. Ids it made up are dropped, and the card's
//!   subject, sender and date come from IMAP, never from the model.
//!
//! The Rust side of `src/lib/agent/jobs/types/email-digest/pipeline.ts`.

use std::collections::HashSet;

use serde_json::{json, Value};

use crate::jobs::pipelines::card_result::{
    parse_digest_config, pick_with_retry, FieldType, ResultSchema,
};
use crate::jobs::pipelines::{PipelineContext, PipelineOutcome};
use crate::tools::native::email::{configured_email_accounts, EmailListingSummary};

/// Listings asked of each account; the model picks from these.
const LIST_PER_ACCOUNT: u32 = 50;
/// Snippet characters the model sees per message.
const SNIPPET_CHARS: usize = 160;
const DEFAULT_HOURS: u32 = 24;
const DEFAULT_MAX: usize = 8;

const FETCH: i64 = 0;
const PICK: i64 = 1;

const SYSTEM_PROMPT: &str = "You sort a person’s unread email by their own rule. You answer with JSON only, and you only use ids from the list you are given.";

/// One unread message the model may pick.
#[derive(Clone, Debug)]
struct EmailCandidate {
    /// `accountId|messageId`: unique across accounts.
    id: String,
    account_id: String,
    message_id: String,
    from: String,
    subject: String,
    date: String,
    snippet: String,
}

impl From<EmailListingSummary> for EmailCandidate {
    fn from(l: EmailListingSummary) -> Self {
        let from = if l.from_name.is_empty() {
            l.from_email
        } else {
            format!("{} <{}>", l.from_name, l.from_email)
        };
        Self {
            id: format!("{}|{}", l.account_id, l.message_id),
            account_id: l.account_id,
            message_id: l.message_id,
            from,
            subject: l.subject,
            date: l.date,
            snippet: l.snippet,
        }
    }
}

fn pick_prompt(candidates: &[EmailCandidate], rule: &str, max: usize) -> String {
    let lines: Vec<String> = candidates
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let snippet: String = c.snippet.chars().take(SNIPPET_CHARS).collect();
            format!(
                "{}. id: {}\n   From: {}\n   Subject: {}\n   {snippet}",
                i + 1,
                c.id,
                c.from,
                c.subject
            )
        })
        .collect();
    format!(
        "Here are {} unread emails.\n\n{}\n\nWhich of them are important? Important means: {rule}\n\nReply with only a JSON object: {{\"items\":[{{\"id\":\"…\",\"why\":\"…\"}}]}}. Use the ids exactly as written above. Pick at most {max}, most important first, and none if nothing fits. \"why\" says in under 12 words why it matters.",
        candidates.len(),
        lines.join("\n")
    )
}

/// The Fetch stage: unread mail from each chosen account, and a line per account.
async fn fetch_candidates(
    ctx: &PipelineContext,
    account_ids: &[String],
    hours: u32,
) -> Result<(Vec<EmailCandidate>, Vec<String>), String> {
    let configured = configured_email_accounts(&ctx.core.db);
    let mut candidates = Vec::new();
    let mut notes = Vec::new();
    for account_id in account_ids {
        ctx.check_cancelled()?;
        let Some(account) = configured
            .iter()
            .find(|a| a.get("id").and_then(Value::as_str) == Some(account_id.as_str()))
        else {
            notes.push(
                "- An account this job reads was removed in Settings → Integrations → Email."
                    .to_string(),
            );
            continue;
        };
        let label = account
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or(account_id);
        if account.get("enabled").and_then(Value::as_bool) == Some(false) {
            notes.push(format!("- Skipped {label}: it is turned off."));
            continue;
        }
        let listed = ctx
            .core
            .email
            .list_recent(
                account.clone(),
                Some(hours),
                Some(LIST_PER_ACCOUNT),
                true,
                None,
            )
            .await?;
        notes.push(format!("- {label}: {} unread", listed.len()));
        candidates.extend(listed.into_iter().map(EmailCandidate::from));
    }
    Ok((candidates, notes))
}

pub async fn run(ctx: &PipelineContext) -> Result<PipelineOutcome, String> {
    let config = parse_digest_config(
        &ctx.type_config(),
        DEFAULT_HOURS,
        DEFAULT_MAX,
        "accountIds",
        "rule",
    );

    ctx.emit_progress("Listing unread mail");
    ctx.start_step(FETCH, "Fetch");
    let (candidates, notes) = fetch_candidates(ctx, &config.list, config.hours).await?;
    let fetched = if notes.is_empty() {
        "No accounts to read.".to_string()
    } else {
        notes.join("\n")
    };
    ctx.finish_step(FETCH, &fetched, None);

    ctx.start_step(PICK, "Pick");
    if candidates.is_empty() {
        ctx.finish_step(PICK, "No unread mail to pick from.", None);
        return Ok(PipelineOutcome::with_result(json!({ "items": [] })));
    }

    ctx.emit_progress(format!("Picking from {} unread emails", candidates.len()));
    let known: HashSet<String> = candidates.iter().map(|c| c.id.clone()).collect();
    let schema = ResultSchema {
        id_field: "id",
        fields: &[("why", FieldType::String)],
        max: config.max,
    };
    let picked = pick_with_retry(
        ctx,
        "pick",
        SYSTEM_PROMPT,
        &pick_prompt(&candidates, &config.text, config.max),
        &schema,
        &known,
    )
    .await?;

    let mut items: Vec<Value> = Vec::with_capacity(picked.items.len());
    let mut lines: Vec<String> = Vec::with_capacity(picked.items.len() + 1);
    for item in &picked.items {
        let id = item.get("id").and_then(Value::as_str).unwrap_or_default();
        // `keep_known_ids` left only ids that are candidates.
        let Some(c) = candidates.iter().find(|c| c.id == id) else {
            continue;
        };
        let why = item.get("why").and_then(Value::as_str).unwrap_or_default();
        let subject = if c.subject.is_empty() {
            "(no subject)"
        } else {
            c.subject.as_str()
        };
        lines.push(format!("- {subject} — {why}"));
        items.push(json!({
            "id": c.id,
            "why": why,
            "source": {
                "accountId": c.account_id,
                "messageId": c.message_id,
                "from": c.from,
                "subject": c.subject,
                "date": c.date,
                "snippet": c.snippet,
            }
        }));
    }
    if picked.dropped > 0 {
        lines.push(format!(
            "- Ignored {} id(s) the model made up.",
            picked.dropped
        ));
    }
    let output = if lines.is_empty() {
        "Nothing fits the rule.".to_string()
    } else {
        lines.join("\n")
    };
    ctx.finish_step(PICK, &output, Some(&picked.stats));
    Ok(PipelineOutcome::with_result(json!({ "items": items })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_lists_each_candidate_by_id_with_a_cut_snippet() {
        let candidates = vec![EmailCandidate {
            id: "acct|<m1>".into(),
            account_id: "acct".into(),
            message_id: "<m1>".into(),
            from: "Ann <ann@example.com>".into(),
            subject: "Invoice".into(),
            date: "2026-12-01".into(),
            snippet: "x".repeat(400),
        }];
        let prompt = pick_prompt(&candidates, "bills", 3);
        assert!(prompt.starts_with("Here are 1 unread emails."));
        assert!(prompt
            .contains("1. id: acct|<m1>\n   From: Ann <ann@example.com>\n   Subject: Invoice\n"));
        assert!(prompt.contains(&"x".repeat(SNIPPET_CHARS)));
        assert!(!prompt.contains(&"x".repeat(SNIPPET_CHARS + 1)));
        assert!(prompt.contains("Important means: bills"));
        assert!(prompt.contains("Pick at most 3,"));
    }
}
