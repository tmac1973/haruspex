//! `research`: walk the job's steps in order, each a fresh conversation with
//! the previous step's output put ahead of its prompt. The first failure
//! halts the run; the steps after it stay `pending`.
//!
//! The Rust side of `src/lib/agent/jobs/types/research/pipeline.ts`.

use crate::jobs::pipelines::{
    step_stats_from_turn, PipelineContext, PipelineOutcome, TurnSpec, DEFAULT_TURN_ITERATIONS,
};
use crate::prompts::chat::{build_chat_system_prompt, ChatPromptContext};
use crate::time_util::now_ms;

/// Tool rounds a step marked Deep research may take.
const DEEP_RESEARCH_ITERATIONS: u32 = 25;

/// A step's prompt as the model gets it: the step before's output, then the
/// step's own text. The first step, and a step after an empty output, run
/// as written.
pub fn render_prompt(step_index: usize, authored: &str, prior_output: &str) -> String {
    if step_index == 0 || prior_output.is_empty() {
        authored.to_string()
    } else {
        format!("{prior_output}\n\n{authored}")
    }
}

pub async fn run(ctx: &PipelineContext) -> Result<PipelineOutcome, String> {
    // A research step is a chat turn nobody watches, so it runs under the
    // chat prompt.
    let system = build_chat_system_prompt(&ChatPromptContext {
        tier: ctx.descriptor.capability_tier,
        workdir: ctx.workdir.as_ref().map(|p| p.display().to_string()),
        deferred_families: ctx.core.tools.deferred_families().keys().cloned().collect(),
        memories: Vec::new(),
        skills_section: None,
        custom_instructions: None,
    });

    let total = ctx.job.steps.len();
    let mut prior_output = String::new();
    for (index, step) in ctx.job.steps.iter().enumerate() {
        ctx.check_cancelled()?;
        let ordering = index as i64;
        let rendered = render_prompt(index, &step.prompt, &prior_output);
        ctx.emit_progress(format!("Research step {}/{total}", index + 1));
        ctx.start_step(ordering, &rendered);

        let started = now_ms();
        let tag = format!("step-{}", index + 1);
        let mut spec = TurnSpec::new(&tag, system.clone(), rendered);
        spec.max_iterations = if step.deep_research {
            DEEP_RESEARCH_ITERATIONS
        } else {
            DEFAULT_TURN_ITERATIONS
        };
        spec.deep_research = step.deep_research;
        // An error leaves the step open; the runner closes it as failed or
        // cancelled.
        let turn = ctx.run(spec).await?;
        let stats = step_stats_from_turn(&turn, now_ms() - started);

        // A report cut off at the step limit is still most of a report, and
        // far more use to the next step than a failed run. The note is for
        // the reader, not the next step's prompt.
        let shown = if turn.stop_reason.as_deref() == Some("max_iterations") {
            format!(
                "{}\n\n---\n\n_Cut off: the step reached its limit of tool rounds._",
                turn.final_answer
            )
        } else {
            turn.final_answer.clone()
        };
        ctx.finish_step(ordering, &shown, Some(&stats));
        prior_output = turn.final_answer;
    }
    Ok(PipelineOutcome::none())
}

#[cfg(test)]
mod tests {
    use super::render_prompt;

    #[test]
    fn the_first_step_runs_as_written() {
        assert_eq!(render_prompt(0, "Find X", "ignored"), "Find X");
    }

    #[test]
    fn a_later_step_gets_the_output_before_it() {
        assert_eq!(
            render_prompt(1, "Summarise", "Report A"),
            "Report A\n\nSummarise"
        );
        assert_eq!(render_prompt(2, "Summarise", ""), "Summarise");
    }
}
