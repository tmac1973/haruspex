//! `email_research`, a port in progress. NOT at parity with
//! `src/lib/agent/jobs/types/email-research/` (#1541): the desktop window
//! runs this job type, and this module must not run for real until it has
//! the TypeScript pipeline's safeguards. It is missing:
//! - the check that a candidate is not one of the job's own replies, without
//!   which a reply that lands back in the Inbox can be answered again;
//! - the daily limit on answered requests;
//! - the floor at the job's creation time, so older mail is never answered;
//! - the wait for a Sent copy and its expiry, the "claimed elsewhere"
//!   outcome of the move, and the resume of a run cut off mid-claim, mid-
//!   research or mid-send;
//! - the thread's earlier requests in the prompt, the failure note, the send
//!   retries, the pruning of old rows, and the one-job-per-account check.
//!
//! What it does: scans the account's Inbox for self-sent messages with the
//! trigger phrase, checks each has a copy in Sent, records it in
//! `email_requests`, moves it out of the Inbox, runs a web-research turn and
//! replies in the thread.

use serde_json::{json, Value};

use crate::db::{EmailRequestPatch, NewEmailRequest};
use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::mail_html::{render_email_html, render_email_plain};
use crate::jobs::pipelines::PipelineContext;
use crate::tools::native::email::{configured_email_accounts, EmailReplyRequest};

const SCAN_WINDOW_MS: i64 = 48 * 60 * 60 * 1000;
const SYSTEM_PROMPT: &str = "You are Haruspex answering a research request sent by the user over email. Use `web_search` and `fetch_url` to verify facts and produce a clear, well-structured markdown answer with inline source links.";

fn strip_phrase(subject: &str, phrase: &str) -> String {
    if phrase.is_empty() {
        return subject.trim().to_string();
    }
    let lower_subj = subject.to_ascii_lowercase();
    let lower_phrase = phrase.to_ascii_lowercase();
    if let Some(pos) = lower_subj.find(&lower_phrase) {
        let mut out = String::new();
        out.push_str(&subject[..pos]);
        out.push_str(&subject[pos + phrase.len()..]);
        out.trim()
            .trim_start_matches([':', '-', '—', '–'])
            .trim()
            .to_string()
    } else {
        subject.trim().to_string()
    }
}

fn new_reply_message_id(email_address: &str) -> String {
    let domain = email_address
        .trim()
        .rsplit_once('@')
        .map(|(_, d)| d)
        .filter(|d| !d.is_empty())
        .unwrap_or("localhost");
    format!("haruspex-{}@{domain}", uuid::Uuid::new_v4().simple())
}

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    ctx.emit_progress("Checking inbox for email requests");
    let cfg = ctx.type_config();
    let account_id = cfg
        .get("accountId")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let phrase = cfg
        .get("phrase")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let (Some(account_id), Some(phrase)) = (account_id, phrase) else {
        return Ok(JobRunOutput {
            kind: "email_research".into(),
            title: ctx.job.name.clone(),
            summary: "No email request account or trigger phrase configured.".into(),
            markdown: String::new(),
            items: Vec::new(),
            notebook_id: None,
        });
    };

    let configured = configured_email_accounts(&ctx.core.db);
    let Some(acct) = configured
        .iter()
        .find(|a| a.get("id").and_then(|v| v.as_str()) == Some(account_id))
        .cloned()
    else {
        return Err("The email account was removed — Settings → Integrations → Email.".into());
    };
    if !acct
        .get("enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
    {
        return Err("The email account is turned off — Settings → Integrations → Email.".into());
    }
    if !acct
        .get("sendEnabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return Err(
            "Allow sending is off for this email account — Settings → Integrations → Email.".into(),
        );
    }
    let account_addr = acct
        .get("emailAddress")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let now_ms = chrono::Utc::now().timestamp_millis();
    let since_ms = now_ms - SCAN_WINDOW_MS;
    let candidates = ctx
        .core
        .email
        .request_scan(acct.clone(), phrase, since_ms)
        .await?;
    log::info!(
        "email_research: job={} scanned {} candidate(s)",
        ctx.job.id,
        candidates.len(),
    );

    let mut items: Vec<Value> = Vec::new();
    let mut log_lines: Vec<String> = Vec::new();

    for cand in candidates {
        if ctx.cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
        if cand.message_id.is_empty() {
            continue;
        }
        if let Ok(Some(existing)) = ctx.core.db.email_request_get(ctx.job.id, &cand.message_id) {
            if matches!(
                existing.state.as_str(),
                "answered" | "failed" | "ignored" | "sending"
            ) {
                continue;
            }
        }

        let in_sent = ctx
            .core
            .email
            .request_sent_has(acct.clone(), &cand.message_id, phrase)
            .await
            .unwrap_or(false);
        if !in_sent {
            log::info!("email_research: skipping candidate message (no matching Sent copy yet)");
            continue;
        }

        let thread_id = cand
            .references
            .first()
            .cloned()
            .or_else(|| cand.in_reply_to.clone())
            .unwrap_or_else(|| cand.message_id.clone());

        let _ = ctx.core.db.email_request_insert(&NewEmailRequest {
            job_id: ctx.job.id,
            message_id: cand.message_id.clone(),
            thread_id,
            references: cand.references.clone(),
            subject: cand.subject.clone(),
            state: "researching".into(),
            reason: None,
            auth: None,
            run_id: Some(ctx.run_id),
        });

        // Read the full email body BEFORE moving the message out of INBOX,
        // because `&cand.handle` is an INBOX UID that becomes invalid once moved.
        let full_msg = ctx
            .core
            .email
            .read_message(acct.clone(), &cand.handle)
            .await
            .unwrap_or_else(|e| {
                log::warn!("email_research: failed to read message body before move: {e}");
                cand.subject.clone()
            });

        let moved = ctx
            .core
            .email
            .request_move(acct.clone(), &cand.handle, false)
            .await
            .unwrap_or(false);
        if !moved {
            log_lines.push(format!("- {}: already claimed elsewhere.", cand.subject));
            continue;
        }

        let row = match ctx
            .core
            .db
            .email_request_get(ctx.job.id, &cand.message_id)?
        {
            Some(r) => r,
            None => continue,
        };

        let clean_subject = strip_phrase(&cand.subject, phrase);
        let display_subject = if clean_subject.is_empty() {
            "(no subject)".to_string()
        } else {
            clean_subject.clone()
        };

        let question = format!("Subject: {display_subject}\n\n{full_msg}");

        ctx.emit_progress(format!("Researching: {display_subject}"));
        // Web-only tools (matches TS RESEARCH_TOOLS — never scans inbox or touches local files).
        let answer = ctx
            .run_turn_with_tools(
                "answer",
                SYSTEM_PROMPT,
                question.clone(),
                10,
                &["web_search", "fetch_url"],
            )
            .await?;

        let reply_id = new_reply_message_id(&account_addr);
        let _ = ctx.core.db.email_request_update(
            row.id,
            &EmailRequestPatch {
                question: Some(question),
                answer: Some(answer.clone()),
                reply_kind: Some("answer".into()),
                reply_message_id: Some(reply_id.clone()),
                state: Some("sending".into()),
                ..Default::default()
            },
        );

        let reply_req = EmailReplyRequest {
            reply_message_id: reply_id,
            request_message_id: cand.message_id.clone(),
            references: cand.references.clone(),
            subject: cand.subject.clone(),
            text: render_email_plain(&answer),
            html: render_email_html(&answer),
        };
        match ctx.core.email.request_reply(acct.clone(), reply_req).await {
            Ok(()) => {
                let _ = ctx.core.db.email_request_update(
                    row.id,
                    &EmailRequestPatch {
                        state: Some("answered".into()),
                        reason: Some(String::new()),
                        ..Default::default()
                    },
                );
                items.push(json!({
                    "id": row.id.to_string(),
                    "subject": display_subject,
                }));
                log_lines.push(format!("- {display_subject}: answered and emailed reply."));
            }
            Err(e) => {
                log::warn!(
                    "email_research: failed to send reply for row {}: {e}",
                    row.id
                );
                let _ = ctx.core.db.email_request_update(
                    row.id,
                    &EmailRequestPatch {
                        state: Some("failed".into()),
                        reason: Some("send_failed".into()),
                        ..Default::default()
                    },
                );
                log_lines.push(format!("- {display_subject}: failed to send reply ({e})."));
            }
        }
    }

    let summary = if items.is_empty() {
        "No new email requests found.".into()
    } else {
        format!("Answered {} email request(s).", items.len())
    };
    let markdown = if log_lines.is_empty() {
        summary.clone()
    } else {
        log_lines.join("\n")
    };

    Ok(JobRunOutput {
        kind: "email_research".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown,
        items,
        notebook_id: None,
    })
}
