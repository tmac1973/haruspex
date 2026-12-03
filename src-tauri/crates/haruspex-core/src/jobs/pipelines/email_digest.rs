//! `email_digest` unattended pipeline: triages recent emails into a structured digest.

use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::PipelineContext;

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    ctx.emit_progress("Preparing email digest");
    let cfg = ctx.type_config();
    let topic_hint = cfg
        .get("instructions")
        .or_else(|| cfg.get("prompt"))
        .and_then(|v| v.as_str())
        .unwrap_or("Summarize important unread emails, action items, and deadlines.");

    let system = "You are Haruspex running an unattended Email Digest job. Produce a concise markdown digest grouped by priority and required action.";
    let answer = ctx.run_turn("digest", system, topic_hint, 6).await?;
    let summary = answer
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("Email digest ready")
        .chars()
        .take(200)
        .collect();

    Ok(JobRunOutput {
        kind: "email_digest".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown: answer,
        items: Vec::new(),
        notebook_id: None,
    })
}
