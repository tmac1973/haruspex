//! `guided_planning` multi-stage pipeline with interactive Q&A via
//! `InteractionDelegate` and tier-aware verification bounds
//! (`MAX_VERIFY_ROUNDS = 2` on `medium`, `5` on `small-lean`).

use crate::inference::ModelCapabilityTier;
use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::PipelineContext;
use crate::tools::UserQuestionRequest;

pub const MAX_VERIFY_ROUNDS_MEDIUM: u32 = 2;
pub const MAX_VERIFY_ROUNDS_LEAN: u32 = 5;

pub fn max_verify_rounds_for_tier(tier: ModelCapabilityTier) -> u32 {
    match tier {
        ModelCapabilityTier::Medium => MAX_VERIFY_ROUNDS_MEDIUM,
        ModelCapabilityTier::SmallLean => MAX_VERIFY_ROUNDS_LEAN,
    }
}

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    let cfg = ctx.type_config();
    let goal = cfg
        .get("goal")
        .and_then(|v| v.as_str())
        .map(String::from)
        .or_else(|| ctx.job.description.clone())
        .unwrap_or_else(|| ctx.job.name.clone());

    ctx.emit_progress("Guided planning: clarifying requirements");
    let interview_answer = ctx
        .interaction
        .ask_user(
            UserQuestionRequest {
                session_id: format!("job-{}-run-{}", ctx.job.id, ctx.run_id),
                question: format!("Any constraints or priorities for '{goal}'?"),
                options: Vec::new(),
                multi_select: false,
            },
            ctx.cancel.clone(),
        )
        .await
        .ok();

    let system = "You are Haruspex running a Guided Planning job. Produce a clear, dependency-ordered, phased implementation plan in markdown.";
    let draft_prompt = match interview_answer.as_deref() {
        Some(ans) if !ans.trim().is_empty() => {
            format!("Goal: {goal}\n\nUser clarification: {ans}\n\nDraft the phased implementation plan.")
        }
        _ => format!("Goal: {goal}\n\nDraft the phased implementation plan."),
    };

    ctx.emit_progress("Guided planning: drafting phased plan");
    let mut plan = ctx.run_turn("draft", system, draft_prompt, 8).await?;

    let max_rounds = max_verify_rounds_for_tier(ctx.descriptor.capability_tier);
    for round in 1..=max_rounds {
        ctx.emit_progress(format!(
            "Guided planning: verification round {round}/{max_rounds}"
        ));
        let check = ctx
            .run_turn(
                &format!("verify-{round}"),
                system,
                format!(
                    "Review this plan for missing dependencies, ambiguities, or gaps. Reply with `VERIFIED` if ready, or return the improved plan:\n\n{plan}"
                ),
                4,
            )
            .await?;
        if check.trim().eq_ignore_ascii_case("VERIFIED") || check.contains("VERIFIED") {
            break;
        }
        plan = check;
    }

    let summary = plan
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("Guided plan ready")
        .chars()
        .take(200)
        .collect();

    Ok(JobRunOutput {
        kind: "guided_planning".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown: plan,
        items: Vec::new(),
        notebook_id: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_round_bounds_match_tier() {
        assert_eq!(max_verify_rounds_for_tier(ModelCapabilityTier::Medium), 2);
        assert_eq!(
            max_verify_rounds_for_tier(ModelCapabilityTier::SmallLean),
            5
        );
    }
}
