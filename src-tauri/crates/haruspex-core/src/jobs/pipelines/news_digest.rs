//! `news_digest` unattended pipeline: gathers topic updates for the Home news card.

use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::PipelineContext;

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    ctx.emit_progress("Compiling news digest");
    let cfg = ctx.type_config();
    let topics: Vec<String> = cfg
        .get("topics")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let user_prompt = if topics.is_empty() {
        format!(
            "Compile a concise news digest for '{}'. {}",
            ctx.job.name,
            ctx.job.description.as_deref().unwrap_or("")
        )
    } else {
        format!(
            "Compile a concise news digest covering these topics: {}. Group headlines by topic with brief takeaways.",
            topics.join(", ")
        )
    };

    let system = "You are Haruspex running an unattended News Digest job. Produce a crisp, scannable markdown digest with source links.";
    let answer = ctx.run_turn("news", system, user_prompt, 8).await?;
    let summary = answer
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("News digest ready")
        .chars()
        .take(200)
        .collect();

    Ok(JobRunOutput {
        kind: "news_digest".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown: answer,
        items: Vec::new(),
        notebook_id: None,
    })
}
