//! `research` unattended pipeline: executes authored research steps and synthesizes a report.

use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::PipelineContext;

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    let cfg = ctx.type_config();
    let notebook_id = cfg
        .get("notebook_output_id")
        .and_then(|v| v.as_str())
        .map(String::from);

    let prompts: Vec<String> = if ctx.job.steps.is_empty() {
        let fallback = ctx
            .job
            .description
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(String::from)
            .unwrap_or_else(|| ctx.job.name.clone());
        vec![fallback]
    } else {
        ctx.job.steps.iter().map(|s| s.prompt.clone()).collect()
    };

    let mut sections = Vec::with_capacity(prompts.len());
    for (idx, prompt) in prompts.iter().enumerate() {
        ctx.emit_progress(format!("Research step {}/{}", idx + 1, prompts.len()));
        let system = "You are Haruspex running an unattended research job. Produce a concise, well-structured, factual markdown report with citations where available.";
        let answer = ctx
            .run_turn(&format!("step-{}", idx + 1), system, prompt.clone(), 8)
            .await?;
        sections.push(answer);
    }

    let markdown = sections.join("\n\n---\n\n");
    let summary = markdown
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("Research complete")
        .chars()
        .take(200)
        .collect();

    Ok(JobRunOutput {
        kind: "research".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown,
        items: Vec::new(),
        notebook_id,
    })
}
