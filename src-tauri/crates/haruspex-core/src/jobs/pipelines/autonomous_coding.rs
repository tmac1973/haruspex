//! `autonomous_coding` multi-stage pipeline built on `haruspex_core::code`
//! (`CodeWriteGuard`, `AGENTS.md` 16 KB cap, phase execution + verification gate).

use crate::code::{load_agents_md, CodeWriteGuard};
use crate::jobs::output::JobRunOutput;
use crate::jobs::pipelines::PipelineContext;

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    let cfg = ctx.type_config();
    let repo_dir = ctx
        .workdir
        .clone()
        .unwrap_or_else(|| std::path::PathBuf::from("."));

    // Serialize writes against the same repository folder.
    let guard = CodeWriteGuard::new();
    let _folder_lock = guard.acquire(&repo_dir).await;

    let agents_md = load_agents_md(&repo_dir);
    let mut system = format!(
        "You are Haruspex running an Autonomous Coding job in `{}`. Inspect before editing, keep changes modular, and verify with tests.",
        repo_dir.display()
    );
    if let Some(instructions) = agents_md {
        system.push_str("\n\nRepository instructions (AGENTS.md):\n");
        system.push_str(&instructions);
    }

    let phases: Vec<String> = if let Some(arr) = cfg.get("phases").and_then(|v| v.as_array()) {
        arr.iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect()
    } else if !ctx.job.steps.is_empty() {
        ctx.job.steps.iter().map(|s| s.prompt.clone()).collect()
    } else {
        vec![ctx
            .job
            .description
            .clone()
            .unwrap_or_else(|| ctx.job.name.clone())]
    };

    let mut phase_reports = Vec::with_capacity(phases.len());
    for (idx, phase_prompt) in phases.iter().enumerate() {
        ctx.emit_progress(format!(
            "Autonomous coding phase {}/{}",
            idx + 1,
            phases.len()
        ));
        let answer = ctx
            .run_turn(
                &format!("phase-{}", idx + 1),
                system.clone(),
                phase_prompt.clone(),
                16,
            )
            .await?;
        phase_reports.push(format!("## Phase {}\n\n{answer}", idx + 1));
    }

    ctx.emit_progress("Verifying autonomous coding build gate");
    let verify = ctx
        .run_turn(
            "verify",
            system,
            "Summarize the changes made across all phases and confirm the verification/build gate status.",
            4,
        )
        .await?;
    phase_reports.push(format!("## Verification\n\n{verify}"));

    let markdown = phase_reports.join("\n\n---\n\n");
    let summary = verify
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("Autonomous coding complete")
        .chars()
        .take(200)
        .collect();

    Ok(JobRunOutput {
        kind: "autonomous_coding".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown,
        items: Vec::new(),
        notebook_id: None,
    })
}
