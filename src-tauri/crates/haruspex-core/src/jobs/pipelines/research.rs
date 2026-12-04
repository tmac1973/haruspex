//! `research` unattended pipeline: executes authored research steps and synthesizes a report.

use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::{step_stats_from_turn, PipelineContext};
use crate::time_util::now_ms;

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
        let ordering = idx as i64;
        let step_start = now_ms();
        ctx.emit_progress(format!("Research step {}/{}", idx + 1, prompts.len()));
        let _ = ctx
            .core
            .db
            .mark_run_step_started(ctx.run_id, ordering, step_start, prompt);
        let system = "You are Haruspex running an unattended research job. Produce a concise, well-structured, factual markdown report with citations where available.";
        let res = ctx
            .run_turn_detailed(
                &format!("step-{}", idx + 1),
                system,
                prompt.clone(),
                8,
                None,
                Vec::new(),
                None,
            )
            .await?;
        let stats = step_stats_from_turn(&res, now_ms() - step_start);
        let _ = ctx.core.db.mark_run_step_finished(
            ctx.run_id,
            ordering,
            "succeeded",
            Some(&res.final_answer),
            None,
            now_ms(),
            Some(&stats),
        );
        sections.push(res.final_answer);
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
