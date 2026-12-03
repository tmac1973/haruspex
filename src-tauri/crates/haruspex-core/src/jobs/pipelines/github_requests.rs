//! `github_requests` unattended pipeline: triages GitHub PRs and review requests.

use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::PipelineContext;

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    ctx.emit_progress("Triaging GitHub requests");
    let cfg = ctx.type_config();
    let repos: Vec<String> = cfg
        .get("repos")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();

    let user_prompt = if repos.is_empty() {
        format!(
            "Triage open GitHub pull requests and review requests for '{}'. Highlight urgent reviews and CI failures.",
            ctx.job.name
        )
    } else {
        format!(
            "Triage open GitHub pull requests and review requests across: {}. Highlight urgent reviews and CI failures.",
            repos.join(", ")
        )
    };
    let system = "You are Haruspex running an unattended GitHub Requests triage job. Produce a concise markdown summary of actionable PRs and reviews.";
    let answer = ctx.run_turn("github", system, user_prompt, 6).await?;
    let summary = answer
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("GitHub triage ready")
        .chars()
        .take(200)
        .collect();

    Ok(JobRunOutput {
        kind: "github_requests".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown: answer,
        items: Vec::new(),
        notebook_id: None,
    })
}
