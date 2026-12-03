//! `notebook_refresh` unattended pipeline: refreshes a target notebook's summary & sources.

use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::PipelineContext;

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    ctx.emit_progress("Refreshing notebook sources");
    let cfg = ctx.type_config();
    let notebook_id = cfg
        .get("notebook_id")
        .or_else(|| cfg.get("notebookId"))
        .and_then(|v| v.as_str())
        .map(String::from);

    let user_prompt = format!(
        "Refresh the notebook '{}' (id: {}). Summarize new findings and highlight any changes since the previous refresh.",
        ctx.job.name,
        notebook_id.as_deref().unwrap_or("default")
    );
    let system = "You are Haruspex running an unattended Notebook Refresh job. Produce updated markdown notes summarizing the latest state.";
    let answer = ctx.run_turn("refresh", system, user_prompt, 6).await?;
    let summary = answer
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("Notebook refreshed")
        .chars()
        .take(200)
        .collect();

    Ok(JobRunOutput {
        kind: "notebook_refresh".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown: answer,
        items: Vec::new(),
        notebook_id,
    })
}
