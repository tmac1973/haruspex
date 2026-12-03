//! `video_sequence` multi-stage pipeline: storyboard → shot list → sequence render summary.

use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::PipelineContext;

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    let cfg = ctx.type_config();
    let concept = cfg
        .get("concept")
        .or_else(|| cfg.get("prompt"))
        .and_then(|v| v.as_str())
        .map(String::from)
        .or_else(|| ctx.job.description.clone())
        .unwrap_or_else(|| ctx.job.name.clone());

    let system = "You are Haruspex running a Video Sequence pipeline. Break concepts into timed shots with camera, lighting, and transition continuity.";

    ctx.emit_progress("Video sequence: planning storyboard and shot list");
    let storyboard = ctx
        .run_turn(
            "storyboard",
            system,
            format!("Create a shot-by-shot storyboard for: {concept}"),
            6,
        )
        .await?;

    ctx.emit_progress("Video sequence: assembling final sequence plan");
    let sequence = ctx
        .run_turn(
            "sequence",
            system,
            format!("Finalize the cut timing, audio cues, and render plan for:\n\n{storyboard}"),
            6,
        )
        .await?;

    let markdown = format!("## Storyboard\n\n{storyboard}\n\n## Sequence Plan\n\n{sequence}");
    let summary = sequence
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("Video sequence complete")
        .chars()
        .take(200)
        .collect();

    Ok(JobRunOutput {
        kind: "video_sequence".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown,
        items: Vec::new(),
        notebook_id: None,
    })
}
