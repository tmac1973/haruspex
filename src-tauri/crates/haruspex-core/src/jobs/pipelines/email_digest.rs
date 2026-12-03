//! `email_digest` unattended pipeline: backs Home's Important emails card.
//!
//! 1. Fetch: lists unread INBOX messages from each configured email account via `EmailService`.
//! 2. Pick: runs a single tool-less JSON turn to select messages matching the user's rule,
//!    dropping any hallucinated IDs so subjects/senders/dates always come from IMAP.

use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::{extract_picked_items, PipelineContext};
use crate::tools::native::email::configured_email_accounts;

const LIST_PER_ACCOUNT: u32 = 50;
const SNIPPET_CHARS: usize = 160;
const DEFAULT_HOURS: u32 = 24;
const DEFAULT_MAX: usize = 8;

const SYSTEM_PROMPT: &str = "You sort a person's unread email by their own rule. You answer with JSON only, and you only use ids from the list you are given.";

#[derive(Clone, Debug)]
struct EmailCandidate {
    id: String,
    account_id: String,
    message_id: String,
    from: String,
    subject: String,
    date: String,
    snippet: String,
}

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    ctx.emit_progress("Fetching unread emails");
    let cfg = ctx.type_config();
    let account_ids: Vec<String> = cfg
        .get("accountIds")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let rule = cfg
        .get("rule")
        .or_else(|| cfg.get("instructions"))
        .or_else(|| cfg.get("prompt"))
        .and_then(|v| v.as_str())
        .unwrap_or("Important unread emails requiring attention, action items, or deadlines.");
    let hours = cfg
        .get("hours")
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(1, 24 * 30) as u32)
        .unwrap_or(DEFAULT_HOURS);
    let max = cfg
        .get("max")
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(1, 50) as usize)
        .unwrap_or(DEFAULT_MAX);

    let configured = configured_email_accounts(&ctx.core.db);
    let mut candidates = Vec::new();
    let mut notes = Vec::new();

    for acct_id in &account_ids {
        let Some(acct) = configured
            .iter()
            .find(|a| a.get("id").and_then(|v| v.as_str()) == Some(acct_id.as_str()))
        else {
            notes.push(
                "- An account this job reads was removed in Settings → Integrations → Email."
                    .into(),
            );
            continue;
        };
        let enabled = acct
            .get("enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let label = acct
            .get("label")
            .and_then(|v| v.as_str())
            .unwrap_or(acct_id.as_str());
        if !enabled {
            notes.push(format!("- Skipped {label}: it is turned off."));
            continue;
        }
        let listed = ctx
            .core
            .email
            .list_recent(
                acct.clone(),
                Some(hours),
                Some(LIST_PER_ACCOUNT),
                true,
                None,
            )
            .await?;
        notes.push(format!("- {label}: {} unread", listed.len()));
        for l in listed {
            let from = if l.from_name.is_empty() {
                l.from_email.clone()
            } else {
                format!("{} <{}>", l.from_name, l.from_email)
            };
            candidates.push(EmailCandidate {
                id: format!("{}|{}", l.account_id, l.message_id),
                account_id: l.account_id,
                message_id: l.message_id,
                from,
                subject: l.subject,
                date: l.date,
                snippet: l.snippet,
            });
        }
    }

    if candidates.is_empty() {
        log::info!(
            "email_digest: job={} 0 candidates (account_ids={:?}, configured_accounts={})",
            ctx.job.id,
            account_ids,
            configured.len()
        );
        let summary = if notes.is_empty() {
            "No unread mail to pick from.".into()
        } else {
            notes.join("\n")
        };
        return Ok(JobRunOutput {
            kind: "email_digest".into(),
            title: ctx.job.name.clone(),
            summary,
            markdown: notes.join("\n"),
            items: Vec::new(),
            notebook_id: None,
        });
    }

    ctx.emit_progress(format!("Ranking {} unread emails", candidates.len()));
    let mut lines = Vec::with_capacity(candidates.len());
    for (i, c) in candidates.iter().enumerate() {
        let snip: String = c.snippet.chars().take(SNIPPET_CHARS).collect();
        lines.push(format!(
            "{}. id: {}\n   From: {}\n   Subject: {}\n   {}",
            i + 1,
            c.id,
            c.from,
            c.subject,
            snip
        ));
    }
    let prompt = format!(
        "Here are {} unread emails.\n\n{}\n\nWhich of them are important? Important means: {}\n\nReply with only a JSON object: {{\"items\":[{{\"id\":\"…\",\"why\":\"…\"}}]}}. Use the ids exactly as written above. Pick at most {}, most important first, and none if nothing fits. \"why\" says in under 12 words why it matters.",
        candidates.len(),
        lines.join("\n"),
        rule,
        max
    );

    let reply = ctx.run_toolless_turn("pick", SYSTEM_PROMPT, prompt).await?;
    let picked_raw = extract_picked_items(&reply);
    log::info!(
        "email_digest: job={} candidates={} picked_raw={}",
        ctx.job.id,
        candidates.len(),
        picked_raw.len()
    );
    if picked_raw.is_empty() && !reply.trim().is_empty() {
        let preview: String = reply.chars().take(240).collect();
        log::warn!("email_digest: 0 items parsed from reply preview: {preview:?}");
    }
    let by_id: HashMap<&str, &EmailCandidate> =
        candidates.iter().map(|c| (c.id.as_str(), c)).collect();
    let mut seen = HashSet::new();
    let mut items: Vec<Value> = Vec::new();
    let mut md_lines = Vec::new();

    for picked in picked_raw {
        if items.len() >= max {
            break;
        }
        let Some(id) = picked.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        if !seen.insert(id.to_string()) {
            continue;
        }
        let Some(cand) = by_id.get(id) else {
            continue;
        };
        let why = picked
            .get("why")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let subj = if cand.subject.is_empty() {
            "(no subject)"
        } else {
            cand.subject.as_str()
        };
        md_lines.push(format!("- {subj} — {why}"));
        items.push(json!({
            "id": cand.id,
            "why": why,
            "source": {
                "accountId": cand.account_id,
                "messageId": cand.message_id,
                "from": cand.from,
                "subject": cand.subject,
                "date": cand.date,
                "snippet": cand.snippet,
            }
        }));
    }

    let summary = if items.is_empty() {
        "Nothing fits the rule.".into()
    } else {
        format!("{} important email(s)", items.len())
    };
    Ok(JobRunOutput {
        kind: "email_digest".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown: md_lines.join("\n"),
        items,
        notebook_id: None,
    })
}
