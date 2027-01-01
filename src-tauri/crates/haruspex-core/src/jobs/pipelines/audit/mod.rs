//! `audit`: N independent read-only sample turns over the job's folder, then
//! one synthesis step that clusters their findings, checks each cluster
//! against the source in a turn of its own, and writes the report.
//!
//! - Sample: the job's prompt plus the sample instructions. The turn reports
//!   by calling `submit_findings`, which it is forced to at its round limit.
//! - Synthesis: no model for the clustering or the report. Each cluster gets
//!   a verification turn that must end in `submit_verdict`; a turn that gives
//!   none leaves its cluster `uncertain`. Only confirmed findings are in the
//!   report's verified section.
//!
//! The run's result is the findings with their verdicts, which Save to
//! notebook reads. The report goes to `output_file` when the job names one.
//!
//! The Rust side of `src/lib/agent/jobs/types/audit/`.

pub mod cluster;
pub mod notebook;
pub mod report;

use serde_json::{json, Value};

use crate::agent::deferred::recall_result_definition;
use crate::agent::AgentTurnResult;
use crate::db::{JobWithSteps, StepStats};
use crate::jobs::pipelines::{
    add_step_stats, step_stats_from_turn, PipelineContext, PipelineOutcome, TurnSpec, TurnTools,
};
use crate::prompts::chat::{build_chat_system_prompt, ChatPromptContext};
use crate::time_util::now_ms;
use crate::tools::ToolDefinition;

use cluster::{cluster_findings, Cluster, Finding};
use report::{
    audit_run_result, best_detail, build_audit_report, format_location, VerifiedCluster, CONFIRMED,
    REFUTED, UNCERTAIN,
};

pub const SUBMIT_FINDINGS_TOOL: &str = "submit_findings";
pub const SUBMIT_VERDICT_TOOL: &str = "submit_verdict";

const DEFAULT_SAMPLES: f64 = 3.0;
/// Most sample runs an audit takes, whatever its config says.
pub const MAX_AUDIT_RUNS: usize = 20;
/// Tool rounds a sample may take: a whole-codebase sweep is mostly grepping
/// and reading. At the limit the turn is made to call `submit_findings`.
const DEFAULT_SAMPLE_ITERATIONS: f64 = 200.0;
const MAX_SAMPLE_ITERATIONS: f64 = 400.0;
/// Tool rounds one verification turn may take.
const VERIFY_ITERATIONS: u32 = 40;
/// Verification turns a run takes at most. Clusters past it are kept, unverified.
pub const MAX_VERIFICATIONS: usize = 50;

/// The read-only tools a sample or a verification turn is offered.
const READ_TOOLS: &[&str] = super::PROJECT_READ_TOOLS;

/// The synthesis step's label. No model reads it.
pub const SYNTHESIS_PROMPT: &str =
    "Cluster the findings across runs, verify each against source, and write the report.";

pub const DEFAULT_SAMPLE_INSTRUCTIONS: &str = "\
Investigate using the read-only tools available to you. Be efficient — you do \
not need to read every file; once you have enough evidence, stop and report. \
When you are done, report EVERY finding by calling the submit_findings tool \
exactly once with all findings. Anchor each finding to a concrete file and \
line/range. Reporting findings is ONLY done by calling submit_findings — a \
written summary will be discarded. Do not write any files.";

pub const DEFAULT_VERIFY_INSTRUCTIONS: &str = "\
Rigorously verify the finding above against the ACTUAL source using the read-only \
tools, then call submit_verdict.\n\n\
Read EVERY site the claim refers to — the primary location AND any other sites it \
names — before deciding. The cited line numbers may be off; locate the real code by \
name/content rather than trusting them. Then:\n\
- CONFIRM if the specific relationship the claim asserts genuinely holds in the \
source, not merely that related or similar-looking code exists. For a duplication \
claim, the cited sites must contain substantially the SAME logic (copy-pasted or \
near-identical), such that changing one would force the same change in the other. \
Shared names, matching signatures, the same return type, or a similar general purpose \
are NOT duplication on their own — if the actual logic differs, REFUTE. But a wrong or \
imprecise line number is NOT grounds to refute: if the code is real, confirm it and \
report its true location.\n\
- REFUTE only if the described code/relationship does not actually exist anywhere, or \
is superficial and does not hold.\n\
- Use UNCERTAIN only when the tools genuinely cannot settle it.\n\
\nThe finding may also propose a fix (e.g. \"extract a helper named X\"). That proposal \
is NOT part of the claim — never refute because a suggested helper, function, or \
abstraction does not already exist; judge only whether the issue itself is present.\n\
\nIn submit_verdict, set \"location\" to the actual file and line range where the code \
lives (corrected if the finding's was wrong). Default to refuted when the evidence is \
weak — a wrong \"confirmed\" is worse than a wrong \"refuted\". Only confirm what you have \
concretely checked in the source.";

fn sample_count(cfg: &Value) -> usize {
    cfg.get("num_runs")
        .and_then(Value::as_f64)
        .unwrap_or(DEFAULT_SAMPLES)
        .clamp(1.0, MAX_AUDIT_RUNS as f64) as usize
}

fn sample_iterations(cfg: &Value) -> u32 {
    cfg.get("max_iterations")
        .and_then(Value::as_f64)
        .unwrap_or(DEFAULT_SAMPLE_ITERATIONS)
        .floor()
        .clamp(1.0, MAX_SAMPLE_ITERATIONS) as u32
}

/// A text value of the job's config; `None` when it is blank.
fn text<'a>(cfg: &'a Value, key: &str) -> Option<&'a str> {
    cfg.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn audit_prompt(job: &JobWithSteps) -> &str {
    job.steps.first().map_or("", |s| s.prompt.as_str())
}

/// An audit run's step rows: the job's prompt once per sample, then the synthesis.
pub fn plan_step_prompts(job: &JobWithSteps) -> Vec<String> {
    let cfg: Value = job
        .type_config
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let mut prompts = vec![audit_prompt(job).to_string(); sample_count(&cfg)];
    prompts.push(SYNTHESIS_PROMPT.into());
    prompts
}

/// The job's prompt, then the sample instructions: the job's own or the default.
pub fn build_sample_prompt(audit_prompt: &str, instructions: Option<&str>) -> String {
    let instr = instructions
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_SAMPLE_INSTRUCTIONS);
    format!("{}\n\n{instr}", audit_prompt.trim())
}

/// One cluster's verification prompt. The finding under review is always
/// ours; `instructions` is the rubric, the job's own or the default.
pub fn build_verify_prompt(cluster: &Cluster, instructions: Option<&str>) -> String {
    let instr = instructions
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_VERIFY_INSTRUCTIONS);
    let detail = match best_detail(cluster) {
        Some(d) => format!("Detail: {d}\n"),
        None => String::new(),
    };
    format!(
        "Finding under review:\nLocation: {}\nClaim: {}\n{detail}\n{instr}",
        format_location(cluster),
        cluster.title
    )
}

fn submit_findings_tool() -> ToolDefinition {
    ToolDefinition::function(
        SUBMIT_FINDINGS_TOOL,
        "Report your audit findings as structured data. Call this exactly once, at the end, after you have finished investigating. Each finding must be anchored to a concrete file (and line/range where possible).",
        json!({
            "type": "object",
            "properties": {
                "findings": {
                    "type": "array",
                    "description": "All findings from this audit. May be empty if nothing was found.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "file": { "type": "string", "description": "Repo-relative file path." },
                            "lines": {
                                "type": "string",
                                "description": "Line or range, e.g. \"12\" or \"12-40\". Omit for file-level findings."
                            },
                            "title": { "type": "string", "description": "Short one-line claim." },
                            "detail": { "type": "string", "description": "Explanation + concrete evidence." },
                            "category": { "type": "string", "description": "e.g. \"duplication\"." },
                            "severity": { "type": "string", "enum": ["high", "medium", "low", "trivial"] }
                        },
                        "required": ["file", "title", "severity"]
                    }
                }
            },
            "required": ["findings"]
        }),
    )
}

fn submit_verdict_tool() -> ToolDefinition {
    ToolDefinition::function(
        SUBMIT_VERDICT_TOOL,
        "Report your verdict on whether the finding under review is real, after checking it against the actual source. Call this exactly once, at the end.",
        json!({
            "type": "object",
            "properties": {
                "verdict": {
                    "type": "string",
                    "enum": [CONFIRMED, REFUTED, UNCERTAIN],
                    "description": "confirmed = the described code/relationship is genuinely present (even if the finding cited the wrong line); refuted = the issue does not actually exist or is only superficial; uncertain = could not determine."
                },
                "location": {
                    "type": "string",
                    "description": "The actual file and line/range where the code lives, e.g. \"internal/foo.go:120-140\". Provide this whenever you confirm; give the CORRECTED location if the finding's was wrong."
                },
                "evidence": {
                    "type": "string",
                    "description": "Brief justification citing what you found in the source."
                }
            },
            "required": ["verdict"]
        }),
    )
}

/// The arguments of every call to `tool_name` in a turn, oldest first.
fn tool_calls(res: &AgentTurnResult, tool_name: &str) -> Vec<Value> {
    res.messages
        .iter()
        .filter_map(|m| m.tool_calls.as_ref())
        .flatten()
        .filter(|tc| tc.function.name == tool_name)
        .filter_map(|tc| serde_json::from_str::<Value>(&tc.function.arguments).ok())
        .collect()
}

/// What a sample submitted: the last `submit_findings` call that carried a list.
fn submitted_findings(res: &AgentTurnResult) -> Vec<Value> {
    tool_calls(res, SUBMIT_FINDINGS_TOOL)
        .into_iter()
        .rev()
        .find_map(|args| args.get("findings").and_then(Value::as_array).cloned())
        .unwrap_or_default()
}

struct Verdict {
    verdict: String,
    evidence: Option<String>,
    location: Option<String>,
}

/// A verification turn's verdict. Each `submit_verdict` call overrides the
/// fields it names; with no usable call the cluster stays uncertain.
fn submitted_verdict(res: &AgentTurnResult) -> Verdict {
    let mut out = Verdict {
        verdict: UNCERTAIN.into(),
        evidence: None,
        location: None,
    };
    for args in tool_calls(res, SUBMIT_VERDICT_TOOL) {
        if let Some(v) = args.get("verdict").and_then(Value::as_str) {
            if [CONFIRMED, REFUTED, UNCERTAIN].contains(&v) {
                out.verdict = v.to_string();
            }
        }
        if let Some(e) = args.get("evidence").and_then(Value::as_str) {
            out.evidence = Some(e.to_string());
        }
        if let Some(l) = args.get("location").and_then(Value::as_str).map(str::trim) {
            if !l.is_empty() {
                out.location = Some(l.to_string());
            }
        }
    }
    out
}

pub async fn run(ctx: &PipelineContext) -> Result<PipelineOutcome, String> {
    let cfg = ctx.type_config();
    let num_runs = sample_count(&cfg);
    let synthesis = num_runs as i64;
    let system = build_chat_system_prompt(&ChatPromptContext {
        tier: ctx.descriptor.capability_tier,
        workdir: ctx.workdir.as_ref().map(|p| p.display().to_string()),
        deferred_families: ctx.core.tools.deferred_families().into_iter().collect(),
        defer: None,
        lean_section: None,
        skills_section: None,
        custom_instructions: None,
    });

    // 1. Independent samples, each in a fresh context.
    let sample_prompt =
        build_sample_prompt(audit_prompt(&ctx.job), text(&cfg, "sample_instructions"));
    let mut per_run: Vec<Vec<Finding>> = Vec::new();
    for index in 0..num_runs {
        ctx.check_cancelled()?;
        let ordering = index as i64;
        let started = now_ms();
        ctx.emit_progress(format!("Sample {}/{num_runs}", index + 1));
        ctx.start_step(ordering, &sample_prompt);

        let tag = format!("sample-{}", index + 1);
        let mut spec = TurnSpec::new(&tag, system.clone(), sample_prompt.clone());
        spec.max_iterations = sample_iterations(&cfg);
        spec.tools = TurnTools::Only(READ_TOOLS);
        spec.extra_tools = vec![recall_result_definition(), submit_findings_tool()];
        spec.force_final_tool = Some(SUBMIT_FINDINGS_TOOL.into());
        let turn = ctx.run(spec).await?;

        let captured = submitted_findings(&turn);
        let json = serde_json::to_string_pretty(&captured).unwrap_or_else(|_| "[]".into());
        let mut output = format!("**{} finding(s)**\n\n```json\n{json}\n```", captured.len());
        let said = turn.final_answer.trim();
        if !said.is_empty() {
            output.push_str(&format!("\n\n{said}"));
        }
        let stats = step_stats_from_turn(&turn, now_ms() - started);
        ctx.finish_step(ordering, &output, Some(&stats));
        per_run.push(captured.iter().filter_map(Finding::from_value).collect());
    }

    // 2. Cluster across the runs.
    let clusters = cluster_findings(&per_run);
    ctx.start_step(synthesis, SYNTHESIS_PROMPT);

    // 3. Verify each cluster against the source, up to the cap.
    let total = clusters.len().min(MAX_VERIFICATIONS);
    let verify_instructions = text(&cfg, "verify_instructions");
    let mut stats: Option<StepStats> = None;
    let mut verified: Vec<VerifiedCluster> = Vec::new();
    for (index, cluster) in clusters.into_iter().enumerate() {
        ctx.check_cancelled()?;
        if index >= MAX_VERIFICATIONS {
            verified.push(VerifiedCluster {
                cluster,
                verdict: UNCERTAIN.into(),
                evidence: Some(format!(
                    "Not verified — exceeded the {MAX_VERIFICATIONS}-finding verification cap."
                )),
                location: None,
            });
            continue;
        }
        ctx.emit_progress(format!(
            "Verifying {}/{total}: {}",
            index + 1,
            cluster.title
        ));
        let started = now_ms();
        let tag = format!("verify-{}", index + 1);
        let mut spec = TurnSpec::new(
            &tag,
            system.clone(),
            build_verify_prompt(&cluster, verify_instructions),
        );
        spec.max_iterations = VERIFY_ITERATIONS;
        spec.tools = TurnTools::Only(READ_TOOLS);
        spec.extra_tools = vec![recall_result_definition(), submit_verdict_tool()];
        spec.force_final_tool = Some(SUBMIT_VERDICT_TOOL.into());
        let turn = ctx.run(spec).await?;

        let turn_stats = step_stats_from_turn(&turn, now_ms() - started);
        stats = Some(match &stats {
            Some(sum) => add_step_stats(sum, &turn_stats),
            None => turn_stats,
        });
        let Verdict {
            verdict,
            evidence,
            location,
        } = submitted_verdict(&turn);
        verified.push(VerifiedCluster {
            cluster,
            verdict,
            evidence,
            location,
        });
    }

    // 4. The report: the step's output, and the job's file when it names one.
    // A failed write is noted, not fatal.
    let report = build_audit_report(&ctx.job.name, num_runs, &verified);
    let mut output = report.clone();
    if let (Some(file), Some(workdir)) = (text(&cfg, "output_file"), &ctx.workdir) {
        let written =
            crate::tools::native::fs::resolve_path(file, Some(workdir)).and_then(|dest| {
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                crate::tools::created_files::track_run_write_now(&dest, || {
                    std::fs::write(&dest, &report)
                })
                .map_err(|e| e.to_string())
            });
        output.push_str(&match written {
            Ok(()) => format!("\n\n_Report written to {file}._"),
            Err(e) => format!("\n\n_Could not write {file}: {e}_"),
        });
    }
    ctx.finish_step(synthesis, &output, stats.as_ref());
    Ok(PipelineOutcome::with_result(audit_run_result(
        &verified, num_runs,
    )))
}

#[cfg(test)]
mod tests {
    use super::cluster::Member;
    use super::*;

    fn cluster() -> Cluster {
        Cluster {
            file: "a.rs".into(),
            line_start: Some(10),
            line_end: Some(20),
            title: "dup parser".into(),
            severity: "high".into(),
            category: None,
            consensus: 2,
            members: vec![Member {
                finding: Finding {
                    file: "a.rs".into(),
                    lines: None,
                    title: "dup parser".into(),
                    detail: Some("copy of X".into()),
                    category: None,
                    severity: "high".into(),
                },
                run: 0,
            }],
        }
    }

    #[test]
    fn the_sample_prompt_is_the_audit_then_the_instructions() {
        let p = build_sample_prompt("  Find duplicated code.  ", None);
        assert!(p.starts_with("Find duplicated code.\n\nInvestigate using"));
        assert!(p.ends_with("Do not write any files."));
        assert!(p.contains("submit_findings"));
    }

    #[test]
    fn custom_sample_instructions_replace_the_default_and_blank_ones_do_not() {
        let p = build_sample_prompt("Audit X", Some("CUSTOM SAMPLE GUIDANCE"));
        assert_eq!(p, "Audit X\n\nCUSTOM SAMPLE GUIDANCE");
        assert!(build_sample_prompt("Audit X", Some("   ")).contains("submit_findings"));
    }

    #[test]
    fn the_verify_prompt_carries_the_finding_and_the_rubric() {
        let p = build_verify_prompt(&cluster(), None);
        assert!(p.starts_with(
            "Finding under review:\nLocation: a.rs:10-20\nClaim: dup parser\nDetail: copy of X\n\nRigorously verify"
        ));
        for part in [
            "submit_verdict",
            "substantially the SAME logic",
            "superficial",
            "NOT part of the claim",
            "\"location\"",
        ] {
            assert!(p.contains(part), "{part}");
        }
    }

    #[test]
    fn custom_verify_instructions_keep_the_finding_block() {
        let mut c = cluster();
        c.members.clear();
        assert_eq!(
            build_verify_prompt(&c, Some("CUSTOM VERIFY RUBRIC")),
            "Finding under review:\nLocation: a.rs:10-20\nClaim: dup parser\n\nCUSTOM VERIFY RUBRIC"
        );
    }

    #[test]
    fn the_sample_count_and_round_budget_are_clamped() {
        assert_eq!(sample_count(&json!({})), 3);
        assert_eq!(sample_count(&json!({ "num_runs": 1000 })), MAX_AUDIT_RUNS);
        assert_eq!(sample_count(&json!({ "num_runs": 0 })), 1);
        assert_eq!(sample_count(&json!({ "num_runs": -4 })), 1);
        assert_eq!(sample_iterations(&json!({})), 200);
        assert_eq!(sample_iterations(&json!({ "max_iterations": 12.9 })), 12);
        assert_eq!(sample_iterations(&json!({ "max_iterations": 9000 })), 400);
        assert_eq!(sample_iterations(&json!({ "max_iterations": 0 })), 1);
    }
}
