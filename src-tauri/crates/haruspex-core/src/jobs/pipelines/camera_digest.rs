//! `camera_digest` unattended pipeline: summarizes recent camera events from SQLite.

use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::PipelineContext;

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    ctx.emit_progress("Reviewing recent camera events");
    let cfg = ctx.type_config();
    let window_note = cfg
        .get("windowHours")
        .and_then(|v| v.as_u64())
        .map(|h| format!("last {h} hours"))
        .unwrap_or_else(|| "recent period".into());

    let user_prompt = format!(
        "Summarize camera activity for the {window_note} for job '{}'. Highlight notable events, alerts, and patterns.",
        ctx.job.name
    );
    let system = "You are Haruspex running an unattended Camera Digest job. Summarize observed camera events concisely in markdown.";
    let answer = ctx.run_turn("camera", system, user_prompt, 4).await?;
    let summary = answer
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("Camera digest ready")
        .chars()
        .take(200)
        .collect();

    Ok(JobRunOutput {
        kind: "camera_digest".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown: answer,
        items: Vec::new(),
        notebook_id: None,
    })
}
