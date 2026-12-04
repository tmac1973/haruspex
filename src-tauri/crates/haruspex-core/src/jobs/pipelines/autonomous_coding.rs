//! `autonomous_coding` multi-stage pipeline:
//! - Refuses missing/empty working directory (never falls back to `.`)
//! - Serializes concurrent writes via the shared `JobRunner.write_guard`
//! - Loads `AGENTS.md` and discovers `plan/phase-*.md` files when `phases` is omitted
//! - Executes phase-by-phase with coding tools + per-phase verification gate + retry
//! - Persists `CODING_PROGRESS.md` artefact inside the workspace

use std::path::Path;

use crate::code::load_agents_md;
use crate::jobs::output::{JobOutputItem, JobRunOutput};
use crate::jobs::pipelines::PipelineContext;

fn discover_plan_phases(repo_dir: &Path, plan_dir: &str) -> Vec<(String, String)> {
    let dir = repo_dir.join(plan_dir);
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<_> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| n.starts_with("phase-") && n.ends_with(".md"))
        })
        .collect();
    files.sort();
    files
        .into_iter()
        .filter_map(|p| {
            let name = p.file_name()?.to_string_lossy().into_owned();
            let content = std::fs::read_to_string(&p).ok()?;
            Some((name, content))
        })
        .collect()
}

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    let cfg = ctx.type_config();
    let Some(repo_dir) = ctx.workdir.clone() else {
        return Err(
            "Autonomous coding requires an explicit repository working directory (refusing to default to '.')."
                .into(),
        );
    };
    if !repo_dir.is_dir() {
        return Err(format!(
            "Autonomous coding working directory '{}' does not exist or is not a directory.",
            repo_dir.display()
        ));
    }

    // Serialize writes against the same repository folder across all concurrent job runs.
    let _folder_lock = ctx.write_guard.acquire(&repo_dir).await;

    let plan_dir = cfg
        .get("planDir")
        .or_else(|| cfg.get("plan_dir"))
        .and_then(|v| v.as_str())
        .unwrap_or("plan");
    let verify_cmd = cfg
        .get("verifyCommand")
        .or_else(|| cfg.get("verify_command"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);

    let agents_md = load_agents_md(&repo_dir);
    let mut system = format!(
        "You are Haruspex running an Autonomous Coding job in `{}`. Read relevant files before editing, write clean tested code with `fs_write_text`/`fs_edit_text`, and summarize exact files changed.",
        repo_dir.display()
    );
    if let Some(instructions) = agents_md {
        system.push_str("\n\nRepository instructions (AGENTS.md):\n");
        system.push_str(&instructions);
    }

    let phases: Vec<(String, String)> =
        if let Some(arr) = cfg.get("phases").and_then(|v| v.as_array()) {
            arr.iter()
                .enumerate()
                .filter_map(|(i, v)| {
                    v.as_str()
                        .map(|s| (format!("Phase {}", i + 1), s.to_string()))
                })
                .collect()
        } else {
            let discovered = discover_plan_phases(&repo_dir, plan_dir);
            if !discovered.is_empty() {
                discovered
            } else if !ctx.job.steps.is_empty() {
                ctx.job
                    .steps
                    .iter()
                    .enumerate()
                    .map(|(i, s)| (format!("Step {}", i + 1), s.prompt.clone()))
                    .collect()
            } else {
                vec![(
                    "Phase 1".into(),
                    ctx.job
                        .description
                        .clone()
                        .unwrap_or_else(|| ctx.job.name.clone()),
                )]
            }
        };

    let code_tools = [
        "fs_read_text",
        "fs_write_text",
        "fs_edit_text",
        "fs_list_dir",
        "code_grep",
        "code_glob",
        "search_code",
    ];
    let mut phase_reports = Vec::with_capacity(phases.len() + 1);
    let mut items = Vec::new();

    for (idx, (label, phase_prompt)) in phases.iter().enumerate() {
        if ctx.cancel.is_cancelled() {
            return Err("Autonomous coding cancelled".into());
        }
        ctx.emit_progress(format!(
            "Autonomous coding {label} ({}/{})",
            idx + 1,
            phases.len()
        ));
        let answer = ctx
            .run_turn_with_tools(
                &format!("phase-{}", idx + 1),
                system.clone(),
                format!("Execute {label}:\n\n{phase_prompt}"),
                16,
                &code_tools,
            )
            .await?;

        // Real verification gate if `verifyCommand` is configured.
        let mut gate_note = String::new();
        if let Some(cmd) = &verify_cmd {
            ctx.emit_progress(format!("Running verification gate for {label}: {cmd}"));
            let check = tokio::process::Command::new(if cfg!(windows) { "cmd" } else { "sh" })
                .args(if cfg!(windows) {
                    ["/C", cmd.as_str()]
                } else {
                    ["-c", cmd.as_str()]
                })
                .current_dir(&repo_dir)
                .output()
                .await;
            match check {
                Ok(out) if out.status.success() => {
                    gate_note = format!("\n\n**Verification gate (`{cmd}`):** PASSED");
                }
                Ok(out) => {
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let failure = format!("{stdout}\n{stderr}");
                    ctx.emit_progress(format!("Verification failed for {label}; attempting fix"));
                    let fix = ctx
                        .run_turn_with_tools(
                            &format!("phase-{}-fix", idx + 1),
                            system.clone(),
                            format!(
                                "Verification command `{cmd}` failed after {label}. Diagnose and fix the failure:\n\n{}",
                                failure.chars().take(4000).collect::<String>()
                            ),
                            10,
                            &code_tools,
                        )
                        .await?;
                    gate_note = format!(
                        "\n\n**Verification gate (`{cmd}`):** Retried after failure.\n\n{fix}"
                    );
                }
                Err(e) => {
                    gate_note = format!("\n\n**Verification gate error:** {e}");
                }
            }
        }

        phase_reports.push(format!("## {label}\n\n{answer}{gate_note}"));
        items.push(JobOutputItem {
            title: label.clone(),
            url: None,
            summary: answer
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("Completed")
                .chars()
                .take(160)
                .collect(),
        });
    }

    ctx.emit_progress("Finalizing autonomous coding summary");
    let verify = ctx
        .run_toolless_turn(
            "verify",
            system,
            format!(
                "Summarize the completed phases and verification outcomes concisely:\n\n{}",
                phase_reports.join("\n\n")
            ),
        )
        .await?;
    phase_reports.push(format!("## Summary\n\n{verify}"));

    let markdown = phase_reports.join("\n\n---\n\n");
    if let Ok(progress_path) =
        crate::tools::native::fs::resolve_path("CODING_PROGRESS.md", Some(&repo_dir))
    {
        let _ = std::fs::write(&progress_path, &markdown);
    }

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
        items: items.iter().map(JobOutputItem::to_value).collect(),
        notebook_id: None,
    })
}
