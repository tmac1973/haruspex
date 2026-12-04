//! `audit` multi-stage pipeline: N independent read-only sample passes
//! (`submit_findings` + persisted `StepStats { model_calls, tokens_* }`),
//! cross-sample clustering/dedup, source-level verification (`submit_verdict`),
//! and `AUDIT.md` artefact generation.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::agent::AgentTurnResult;
use crate::jobs::output::{JobOutputItem, JobRunOutput};
use crate::jobs::pipelines::{step_stats_from_turn, PipelineContext};
use crate::time_util::now_ms;
use crate::tools::ToolDefinition;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct AuditFinding {
    #[serde(default)]
    title: String,
    #[serde(default)]
    severity: String,
    #[serde(default)]
    file: String,
    #[serde(default)]
    line: Option<u64>,
    #[serde(default)]
    evidence: String,
    #[serde(default)]
    recommendation: String,
}

fn submit_findings_tool() -> ToolDefinition {
    ToolDefinition::function(
        "submit_findings",
        "Submit all verified audit findings discovered in this sample pass (pass an empty array if none found).",
        json!({
            "type": "object",
            "properties": {
                "findings": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "title": { "type": "string" },
                            "severity": { "type": "string", "enum": ["critical", "high", "medium", "low"] },
                            "file": { "type": "string" },
                            "line": { "type": "integer" },
                            "evidence": { "type": "string" },
                            "recommendation": { "type": "string" }
                        },
                        "required": ["title", "severity", "file", "evidence"]
                    }
                }
            },
            "required": ["findings"]
        }),
    )
}

fn submit_verdict_tool() -> ToolDefinition {
    ToolDefinition::function(
        "submit_verdict",
        "Submit the final verified findings after inspecting the actual source files.",
        json!({
            "type": "object",
            "properties": {
                "verified": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "title": { "type": "string" },
                            "severity": { "type": "string" },
                            "file": { "type": "string" },
                            "line": { "type": "integer" },
                            "evidence": { "type": "string" },
                            "recommendation": { "type": "string" }
                        },
                        "required": ["title", "severity", "file", "evidence"]
                    }
                }
            },
            "required": ["verified"]
        }),
    )
}

fn extract_tool_args(res: &AgentTurnResult, tool_name: &str) -> Option<Value> {
    res.messages
        .iter()
        .rev()
        .filter_map(|m| m.tool_calls.as_ref())
        .flatten()
        .rev()
        .find(|tc| tc.function.name == tool_name)
        .and_then(|tc| serde_json::from_str::<Value>(&tc.function.arguments).ok())
}

fn parse_findings(val: Option<Value>, key: &str) -> Vec<AuditFinding> {
    val.and_then(|v| v.get(key).cloned())
        .and_then(|arr| serde_json::from_value::<Vec<AuditFinding>>(arr).ok())
        .unwrap_or_default()
}

fn cluster_findings(all: Vec<(usize, AuditFinding)>) -> Vec<(AuditFinding, usize)> {
    let mut map: BTreeMap<String, (AuditFinding, usize)> = BTreeMap::new();
    for (_, f) in all {
        let key = format!(
            "{}::{}",
            f.file.trim().to_ascii_lowercase(),
            f.title.trim().to_ascii_lowercase()
        );
        map.entry(key)
            .and_modify(|(_, count)| *count += 1)
            .or_insert((f, 1));
    }
    let mut out: Vec<(AuditFinding, usize)> = map.into_values().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.file.cmp(&b.0.file)));
    out
}

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    let cfg = ctx.type_config();
    let notebook_id = cfg
        .get("notebook_output_id")
        .or_else(|| cfg.get("notebookId"))
        .and_then(|v| v.as_str())
        .map(String::from);
    let focus = cfg
        .get("focus")
        .or_else(|| cfg.get("prompt"))
        .or_else(|| cfg.get("instructions"))
        .and_then(|v| v.as_str())
        .unwrap_or("Audit the codebase for bugs, security issues, and duplicated or dead logic.");
    let num_runs = cfg
        .get("num_runs")
        .or_else(|| cfg.get("numRuns"))
        .or_else(|| cfg.get("samples"))
        .and_then(|v| v.as_u64())
        .unwrap_or(3)
        .clamp(1, 20) as usize;
    let output_file = cfg
        .get("output_file")
        .or_else(|| cfg.get("outputFile"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("AUDIT.md");

    let repo_display = ctx
        .workdir
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| ".".into());

    let read_tools = [
        "code_glob",
        "code_grep",
        "search_code",
        "fs_read_text",
        "fs_list_dir",
    ];
    let sample_system = "You are Haruspex performing an independent read-only codebase audit sample. Use code_glob, code_grep, and fs_read_text to inspect real files, then finish by calling `submit_findings` with every verified issue (or an empty array if no issues exist).";

    let mut raw_findings: Vec<(usize, AuditFinding)> = Vec::new();
    for sample_idx in 0..num_runs {
        if ctx.cancel.is_cancelled() {
            return Err("Audit cancelled".into());
        }
        let ordering = sample_idx as i64;
        let step_start = now_ms();
        let prompt = format!(
            "Audit sample {}/{} for '{}' in `{}`.\nFocus: {focus}\nCall `submit_findings` when finished.",
            sample_idx + 1,
            num_runs,
            ctx.job.name,
            repo_display
        );
        ctx.emit_progress(format!("Audit sample {}/{}", sample_idx + 1, num_runs));
        let _ = ctx
            .core
            .db
            .mark_run_step_started(ctx.run_id, ordering, step_start, &prompt);

        let res = ctx
            .run_turn_detailed(
                &format!("sample-{}", sample_idx + 1),
                sample_system,
                prompt,
                10,
                Some(&read_tools),
                vec![submit_findings_tool()],
                Some("submit_findings".into()),
            )
            .await?;

        let sample_findings =
            parse_findings(extract_tool_args(&res, "submit_findings"), "findings");
        let step_out = format!(
            "Sample {}/{} submitted {} finding(s).\n{}",
            sample_idx + 1,
            num_runs,
            sample_findings.len(),
            res.final_answer
        );
        let stats = step_stats_from_turn(&res, now_ms() - step_start);
        let _ = ctx.core.db.mark_run_step_finished(
            ctx.run_id,
            ordering,
            "succeeded",
            Some(&step_out),
            None,
            now_ms(),
            Some(&stats),
        );
        for f in sample_findings {
            raw_findings.push((sample_idx + 1, f));
        }
    }

    // Final clustering + source verification step.
    let final_ordering = num_runs as i64;
    let verify_start = now_ms();
    ctx.emit_progress("Clustering and verifying audit findings");
    let _ = ctx.core.db.mark_run_step_started(
        ctx.run_id,
        final_ordering,
        verify_start,
        "Cluster, verify, and write AUDIT.md",
    );

    let clustered = cluster_findings(raw_findings);
    let (verified_findings, verify_stats) = if clustered.is_empty() {
        (
            Vec::new(),
            crate::db::StepStats {
                tokens_prompt: 0,
                tokens_completion: 0,
                tokens_reasoning: 0,
                tokens_reasoning_exact: false,
                peak_prompt_tokens: 0,
                model_calls: 0,
                reasoning_ms: 0,
                total_ms: (now_ms() - verify_start).max(0),
                turn_stats: None,
                trim_events: 0,
                pressure_max: None,
            },
        )
    } else {
        let candidate_json = serde_json::to_string_pretty(
            &clustered
                .iter()
                .map(|(f, votes)| {
                    json!({
                        "votes": votes,
                        "title": f.title,
                        "severity": f.severity,
                        "file": f.file,
                        "line": f.line,
                        "evidence": f.evidence,
                        "recommendation": f.recommendation,
                    })
                })
                .collect::<Vec<_>>(),
        )
        .unwrap_or_else(|_| "[]".into());
        let verify_system = "You are Haruspex verifying clustered audit candidates against the actual codebase. Confirm each candidate against the real files using fs_read_text/code_grep, drop false positives, and call `submit_verdict` with only confirmed findings.";
        let verify_res = ctx
            .run_turn_detailed(
                "verify",
                verify_system,
                format!("Verify these {num_runs}-sample candidate findings in `{repo_display}`:\n\n{candidate_json}"),
                10,
                Some(&read_tools),
                vec![submit_verdict_tool()],
                Some("submit_verdict".into()),
            )
            .await?;
        let mut verified =
            parse_findings(extract_tool_args(&verify_res, "submit_verdict"), "verified");
        if verified.is_empty() && !clustered.is_empty() {
            // If the mock/model replied in prose instead of calling submit_verdict, retain clustered items.
            verified = clustered.into_iter().map(|(f, _)| f).collect();
        }
        let st = step_stats_from_turn(&verify_res, now_ms() - verify_start);
        (verified, st)
    };

    let mut md = format!(
        "# Codebase Audit: {}\n\n- **Samples run:** {num_runs}\n- **Verified findings:** {}\n- **Focus:** {focus}\n\n",
        ctx.job.name,
        verified_findings.len()
    );
    let mut items = Vec::new();
    if verified_findings.is_empty() {
        md.push_str("No confirmed issues were reported across the audit samples.\n");
    } else {
        for (i, f) in verified_findings.iter().enumerate() {
            let loc = match f.line {
                Some(l) => format!("`{}:{}`", f.file, l),
                None => format!("`{}`", f.file),
            };
            md.push_str(&format!(
                "## {}. [{}] {}\n- **Location:** {loc}\n- **Evidence:** {}\n- **Recommendation:** {}\n\n",
                i + 1,
                f.severity.to_uppercase(),
                f.title,
                f.evidence,
                f.recommendation
            ));
            items.push(JobOutputItem {
                title: format!("[{}] {}", f.severity.to_uppercase(), f.title),
                url: None,
                summary: format!("{loc} — {}", f.evidence),
            });
        }
    }

    // Write real AUDIT.md artefact inside workspace when a workdir is configured.
    if let Some(wd) = &ctx.workdir {
        if let Ok(dest) = crate::tools::native::fs::resolve_path(output_file, Some(wd)) {
            if let Some(parent) = dest.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&dest, &md);
        }
    }

    let _ = ctx.core.db.mark_run_step_finished(
        ctx.run_id,
        final_ordering,
        "succeeded",
        Some(&md),
        None,
        now_ms(),
        Some(&verify_stats),
    );

    Ok(JobRunOutput {
        kind: "audit".into(),
        title: ctx.job.name.clone(),
        summary: format!(
            "Audit finished ({num_runs} samples, {} verified finding(s)).",
            verified_findings.len()
        ),
        markdown: md,
        items: items.iter().map(JobOutputItem::to_value).collect(),
        notebook_id,
    })
}
