//! `model_generation` multi-stage 3D pipeline: geometry spec → build →
//! optional Three.js `render_3d_preview` check via `ExternalToolDelegate`.

use serde_json::json;

use crate::code::run_check_3d;
use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::PipelineContext;

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    let cfg = ctx.type_config();
    let prompt = cfg
        .get("prompt")
        .and_then(|v| v.as_str())
        .map(String::from)
        .or_else(|| ctx.job.description.clone())
        .unwrap_or_else(|| ctx.job.name.clone());

    let system = "You are Haruspex running a 3D Model Generation pipeline. Produce clean geometry specifications, material notes, and verification summaries.";

    ctx.emit_progress("Model generation: building 3D geometry spec");
    let spec = ctx
        .run_turn(
            "spec",
            system,
            format!("Create a detailed 3D model build specification for: {prompt}"),
            6,
        )
        .await?;

    let mut preview_note = String::new();
    if let Some(ext) = ctx.core.external_delegate() {
        if ext.supports("render_3d_preview") {
            ctx.emit_progress("Model generation: running Three.js 3D preview check");
            if let Ok(out) = run_check_3d(
                ext.as_ref(),
                &format!("job-{}-run-{}", ctx.job.id, ctx.run_id),
                json!({ "spec": { "prompt": prompt } }),
                ctx.cancel.clone(),
            )
            .await
            {
                preview_note = format!("\n\n## 3D Preview Check\n\n{}", out.content);
            }
        }
    }

    let markdown = format!("## 3D Model Spec\n\n{spec}{preview_note}");
    let summary = spec
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("3D model generation complete")
        .chars()
        .take(200)
        .collect();

    Ok(JobRunOutput {
        kind: "model_generation".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown,
        items: Vec::new(),
        notebook_id: None,
    })
}
