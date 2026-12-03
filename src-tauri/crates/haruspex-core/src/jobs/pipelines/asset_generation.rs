//! `asset_generation` multi-stage pipeline: spec derivation → anchor → generation report.

use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::PipelineContext;

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    let cfg = ctx.type_config();
    let brief = cfg
        .get("brief")
        .or_else(|| cfg.get("prompt"))
        .and_then(|v| v.as_str())
        .map(String::from)
        .or_else(|| ctx.job.description.clone())
        .unwrap_or_else(|| ctx.job.name.clone());

    let system = "You are Haruspex running an Asset Generation pipeline. Derive consistent visual specifications, style anchors, and asset manifests.";

    ctx.emit_progress("Asset generation: deriving style anchor and spec");
    let spec = ctx
        .run_turn(
            "spec",
            system,
            format!("Derive the style anchor and asset manifest for: {brief}"),
            6,
        )
        .await?;

    ctx.emit_progress("Asset generation: producing final asset summary");
    let report = ctx
        .run_turn(
            "generate",
            system,
            format!("Finalize the generated asset deliverables for this spec:\n\n{spec}"),
            6,
        )
        .await?;

    let markdown = format!("## Style Spec\n\n{spec}\n\n## Deliverables\n\n{report}");
    let summary = report
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("Asset generation complete")
        .chars()
        .take(200)
        .collect();

    Ok(JobRunOutput {
        kind: "asset_generation".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown,
        items: Vec::new(),
        notebook_id: None,
    })
}
