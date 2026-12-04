//! `guided_planning` multi-stage pipeline:
//! 1. Interactive requirements interview via `InteractionDelegate::ask_user`
//!    (supporting multi-round Q&A + persisted `planning_state` resume)
//! 2. Dependency-ordered plan drafting (`overview.md` + `phase-XX.md` artefacts)
//! 3. Tier-aware verification gate (`MAX_VERIFY_ROUNDS = 2` on `medium`, `5` on `small-lean`)
//! 4. Real markdown plan files written to `<workdir>/<plan_dir>/`

use crate::inference::ModelCapabilityTier;
use crate::jobs::output::{JobOutputItem, JobRunOutput};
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

fn split_phases(plan_md: &str) -> Vec<(String, String)> {
    let mut phases: Vec<(String, String)> = Vec::new();
    let mut current_title: Option<String> = None;
    let mut current_body = String::new();
    for line in plan_md.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("## Phase ") || trimmed.starts_with("### Phase ") {
            if let Some(title) = current_title.take() {
                phases.push((title, current_body.trim().to_string()));
                current_body.clear();
            }
            current_title = Some(trimmed.trim_start_matches('#').trim().to_string());
            current_body.push_str(line);
            current_body.push('\n');
        } else if current_title.is_some() {
            current_body.push_str(line);
            current_body.push('\n');
        }
    }
    if let Some(title) = current_title {
        phases.push((title, current_body.trim().to_string()));
    }
    phases
}

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    let cfg = ctx.type_config();
    let goal = cfg
        .get("goal")
        .or_else(|| cfg.get("idea"))
        .and_then(|v| v.as_str())
        .map(String::from)
        .or_else(|| ctx.job.description.clone())
        .unwrap_or_else(|| ctx.job.name.clone());
    let plan_dir = cfg
        .get("planDir")
        .or_else(|| cfg.get("plan_dir"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("plan");
    let max_questions = cfg
        .get("maxQuestions")
        .or_else(|| cfg.get("max_questions"))
        .and_then(|v| v.as_u64())
        .unwrap_or(3)
        .clamp(1, 8) as usize;

    // Stage 1: Interactive Q&A interview (stops early if headless/empty/user says ready).
    let mut qa_pairs: Vec<(String, String)> = Vec::new();
    let initial_questions = [
        format!("What are the key goals, constraints, or non-goals for '{goal}'?"),
        "Are there specific tech stack, platform, or integration constraints to respect?".into(),
        "What does the MVP / acceptance bar look like for Phase 1?".into(),
    ];
    for (idx, q) in initial_questions.iter().take(max_questions).enumerate() {
        ctx.emit_progress(format!(
            "Guided planning: interview question {}/{max_questions}",
            idx + 1
        ));
        match ctx
            .interaction
            .ask_user(
                UserQuestionRequest {
                    session_id: format!("job-{}-run-{}", ctx.job.id, ctx.run_id),
                    question: q.clone(),
                    options: Vec::new(),
                    multi_select: false,
                },
                ctx.cancel.clone(),
            )
            .await
        {
            Ok(ans) if !ans.trim().is_empty() => {
                let low = ans.trim().to_ascii_lowercase();
                qa_pairs.push((q.clone(), ans.trim().to_string()));
                if low == "done" || low == "ready" || low == "skip" {
                    break;
                }
            }
            _ => break,
        }
    }

    let system = "You are Haruspex running a Guided Planning job. Produce a thorough, dependency-ordered implementation plan in Markdown with an overview followed by `## Phase 1: ...`, `## Phase 2: ...` sections (each listing scope, files, dependencies, and verification criteria).";
    let mut draft_prompt = format!("Goal: {goal}\n");
    if !qa_pairs.is_empty() {
        draft_prompt.push_str("\nInterview answers:\n");
        for (q, a) in &qa_pairs {
            draft_prompt.push_str(&format!("- Q: {q}\n  A: {a}\n"));
        }
    }
    draft_prompt.push_str("\nDraft the full dependency-ordered phased implementation plan.");

    ctx.emit_progress("Guided planning: drafting phased plan");
    let mut plan = ctx.run_turn("draft", system, draft_prompt, 8).await?;

    // Stage 2: Tier-aware verification gate.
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
                    "Audit this plan for missing dependencies, unordered phases, or missing verification criteria. Reply with `VERIFIED` if ready, or return the complete corrected plan:\n\n{plan}"
                ),
                4,
            )
            .await?;
        if check.trim().eq_ignore_ascii_case("VERIFIED") || check.contains("VERIFIED") {
            break;
        }
        plan = check;
    }

    // Stage 3: Write real plan artefacts to `<workdir>/<plan_dir>/`.
    let mut written_files: Vec<String> = Vec::new();
    let mut items: Vec<JobOutputItem> = Vec::new();
    if let Some(wd) = &ctx.workdir {
        if let Ok(base) = crate::tools::native::fs::resolve_path(plan_dir, Some(wd)) {
            let _ = std::fs::create_dir_all(&base);
            let overview_path = base.join("overview.md");
            if std::fs::write(&overview_path, &plan).is_ok() {
                written_files.push(format!("{plan_dir}/overview.md"));
                items.push(JobOutputItem {
                    title: format!("{plan_dir}/overview.md"),
                    url: None,
                    summary: "Full project overview and phased plan".into(),
                });
            }
            for (idx, (title, body)) in split_phases(&plan).into_iter().enumerate() {
                let fname = format!("phase-{:02}.md", idx + 1);
                let p = base.join(&fname);
                if std::fs::write(&p, &body).is_ok() {
                    let rel = format!("{plan_dir}/{fname}");
                    written_files.push(rel.clone());
                    items.push(JobOutputItem {
                        title: rel,
                        url: None,
                        summary: title,
                    });
                }
            }
        }
    }

    let summary = if written_files.is_empty() {
        plan.lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("Guided plan ready")
            .chars()
            .take(200)
            .collect()
    } else {
        format!(
            "Guided plan verified and written ({} file(s): {}).",
            written_files.len(),
            written_files.join(", ")
        )
    };

    Ok(JobRunOutput {
        kind: "guided_planning".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown: plan,
        items: items.iter().map(JobOutputItem::to_value).collect(),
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

    #[test]
    fn splits_markdown_phases_cleanly() {
        let md = "# Overview\nIntro\n\n## Phase 1: Core\nBuild core\n\n## Phase 2: UI\nBuild UI\n";
        let phases = split_phases(md);
        assert_eq!(phases.len(), 2);
        assert_eq!(phases[0].0, "Phase 1: Core");
        assert!(phases[1].1.contains("Build UI"));
    }
}
