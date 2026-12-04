//! `audit`, a port in progress. NOT at parity with
//! `src/lib/agent/jobs/types/audit/` (#1541): the desktop window runs this
//! job type. Against the TypeScript pipeline it lacks the job's own audit
//! prompt and custom instructions, the 200-round sample budget, similarity
//! clustering, a verdict per cluster, the report format, and the stored
//! findings that Save to notebook reads.
//!
//! What it does: N read-only sample turns that end in `submit_findings`,
//! exact-match clustering, one turn that must `submit_verdict` on the lot,
//! and a markdown report, written to `output_file` when the job names one.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::agent::AgentTurnResult;
use crate::db::JobWithSteps;
use crate::jobs::output::{JobOutputItem, JobRunOutput};
use crate::jobs::pipelines::{step_stats_from_turn, PipelineContext, TurnSpec, TurnTools};
use crate::time_util::now_ms;
use crate::tools::ToolDefinition;

const DEFAULT_SAMPLES: u64 = 3;
const MAX_SAMPLES: u64 = 20;

fn sample_count(cfg: &Value) -> usize {
    cfg.get("num_runs")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_SAMPLES)
        .clamp(1, MAX_SAMPLES) as usize
}

/// An audit run's step rows: one per sample, then the synthesis.
pub fn plan_step_prompts(job: &JobWithSteps) -> Vec<String> {
    let cfg: Value = job
        .type_config
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let samples = sample_count(&cfg);
    let mut prompts: Vec<String> = (1..=samples)
        .map(|i| format!("Audit sample {i}/{samples}"))
        .collect();
    prompts.push("Cluster, verify, and write the report".into());
    prompts
}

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
    // The audit's prompt is the job's first step, as the editor stores it.
    let focus = ctx
        .job
        .steps
        .first()
        .map(|s| s.prompt.trim())
        .filter(|s| !s.is_empty())
        .ok_or("This audit has no prompt.")?;
    let num_runs = sample_count(&cfg);
    // No file unless the job names one.
    let output_file = cfg
        .get("output_file")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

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
        ctx.check_cancelled()?;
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
        ctx.start_step(ordering, &prompt);

        let tag = format!("sample-{}", sample_idx + 1);
        let mut spec = TurnSpec::new(&tag, sample_system, prompt);
        spec.tools = TurnTools::Only(&read_tools);
        spec.extra_tools = vec![submit_findings_tool()];
        spec.force_final_tool = Some("submit_findings".into());
        let res = ctx.run(spec).await?;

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
        ctx.finish_step(ordering, &step_out, Some(&stats));
        for f in sample_findings {
            raw_findings.push((sample_idx + 1, f));
        }
    }

    // Final clustering + source verification step.
    let final_ordering = num_runs as i64;
    let verify_start = now_ms();
    ctx.emit_progress("Clustering and verifying audit findings");
    ctx.start_step(final_ordering, "Cluster, verify, and write the report");

    let clustered = cluster_findings(raw_findings);
    // No candidates means no verify turn, and a step with no model calls
    // stores no stats rather than zeros.
    let (verified_findings, verify_stats) = if clustered.is_empty() {
        (Vec::new(), None)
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
        let mut spec = TurnSpec::new(
            "verify",
            verify_system,
            format!("Verify these {num_runs}-sample candidate findings in `{repo_display}`:\n\n{candidate_json}"),
        );
        spec.tools = TurnTools::Only(&read_tools);
        spec.extra_tools = vec![submit_verdict_tool()];
        spec.force_final_tool = Some("submit_verdict".into());
        let verify_res = ctx.run(spec).await?;
        // Candidates nobody checked are not verified findings: with no
        // verdict the run fails, rather than report them as confirmed.
        let verdict = extract_tool_args(&verify_res, "submit_verdict")
            .filter(|args| args.get("verified").is_some_and(Value::is_array))
            .ok_or("The verification turn submitted no verdict.")?;
        let verified = parse_findings(Some(verdict), "verified");
        let st = step_stats_from_turn(&verify_res, now_ms() - verify_start);
        (verified, Some(st))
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

    // The report goes to the job's file when it names one. A failed write is
    // noted in the step, not fatal: the report is the step's output too.
    let mut step_output = md.clone();
    if let (Some(file), Some(wd)) = (output_file, &ctx.workdir) {
        let written = crate::tools::native::fs::resolve_path(file, Some(wd)).and_then(|dest| {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&dest, &md).map_err(|e| e.to_string())
        });
        step_output.push_str(&match written {
            Ok(()) => format!("\n\n_Report written to {file}._"),
            Err(e) => format!("\n\n_Could not write {file}: {e}_"),
        });
    }
    ctx.finish_step(final_ordering, &step_output, verify_stats.as_ref());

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
