//! `email_research` unattended pipeline: researches incoming email requests and drafts replies.

use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::PipelineContext;

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    ctx.emit_progress("Researching email requests");
    let cfg = ctx.type_config();
    let prompt = cfg
        .get("instructions")
        .or_else(|| cfg.get("prompt"))
        .and_then(|v| v.as_str())
        .unwrap_or(
            "Review pending email requests, gather supporting facts, and draft clear replies.",
        );

    let system = "You are Haruspex running an unattended Email Research job. Investigate the email questions and produce structured reply drafts in markdown.";
    let answer = ctx.run_turn("research", system, prompt, 8).await?;
    let summary = answer
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("Email research complete")
        .chars()
        .take(200)
        .collect();

    Ok(JobRunOutput {
        kind: "email_research".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown: answer,
        items: Vec::new(),
        notebook_id: None,
    })
}
