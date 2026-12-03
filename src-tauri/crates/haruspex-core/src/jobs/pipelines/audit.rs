//! `audit` unattended pipeline: read-only codebase audit using `code_grep`/`code_glob`/`fs_read_text`.

use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::PipelineContext;

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    ctx.emit_progress("Auditing repository");
    let cfg = ctx.type_config();
    let notebook_id = cfg
        .get("notebook_output_id")
        .and_then(|v| v.as_str())
        .map(String::from);
    let focus = cfg
        .get("focus")
        .or_else(|| cfg.get("prompt"))
        .and_then(|v| v.as_str())
        .unwrap_or("Audit the codebase for bugs, security issues, and dead code.");

    let user_prompt = format!(
        "Perform a read-only codebase audit for '{}' in `{}`. Focus: {focus}",
        ctx.job.name,
        ctx.workdir
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| ".".into())
    );
    let system = "You are Haruspex running an unattended read-only Codebase Audit job. Use code_glob, code_grep, and fs_read_text to verify every finding against actual code, then output a prioritized markdown audit report.";
    let answer = ctx.run_turn("audit", system, user_prompt, 12).await?;
    let summary = answer
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("Audit complete")
        .chars()
        .take(200)
        .collect();

    Ok(JobRunOutput {
        kind: "audit".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown: answer,
        items: Vec::new(),
        notebook_id,
    })
}
