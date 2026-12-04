//! All 13 job pipelines ported to `haruspex-core` (8 unattended + 5 heavy multi-stage).

pub mod asset_generation;
pub mod audit;
pub mod autonomous_coding;
pub mod camera_digest;
pub mod email_digest;
pub mod email_research;
pub mod github_requests;
pub mod guided_planning;
pub mod mail_html;
pub mod model_generation;
pub mod news_digest;
pub mod notebook_refresh;
pub mod research;
pub mod video_sequence;

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::agent::AgentTurnConfig;
use crate::core::HaruspexCore;
use crate::db::JobWithSteps;
use crate::events::CoreEvent;
use crate::inference::BackendDescriptor;
use crate::jobs::output::JobRunOutput;
use crate::tools::{InteractionDelegate, ToolModeProfile};

/// All 13 job types executed by the Rust job runner.
pub const RUST_OWNED_JOB_TYPES: &[&str] = &[
    "research",
    "email_digest",
    "email_research",
    "news_digest",
    "camera_digest",
    "github_requests",
    "notebook_refresh",
    "audit",
    "autonomous_coding",
    "guided_planning",
    "asset_generation",
    "model_generation",
    "video_sequence",
];

/// Interactive-only job types that open with a Q&A interview and must not fire unattended on a schedule.
pub fn supports_unattended_schedule(job_type: &str) -> bool {
    is_rust_owned_job_type(job_type) && job_type != "guided_planning"
}

pub fn is_rust_owned_job_type(job_type: &str) -> bool {
    RUST_OWNED_JOB_TYPES.contains(&job_type)
}

/// Execution context passed to every Rust job pipeline.
pub struct PipelineContext {
    pub core: Arc<HaruspexCore>,
    pub job: JobWithSteps,
    pub run_id: i64,
    pub descriptor: BackendDescriptor,
    pub workdir: Option<PathBuf>,
    pub interaction: Arc<dyn InteractionDelegate>,
    pub write_guard: Arc<crate::code::CodeWriteGuard>,
    pub cancel: CancellationToken,
}

impl PipelineContext {
    pub fn type_config(&self) -> Value {
        self.job
            .type_config
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or(Value::Null)
    }

    pub fn emit_progress(&self, detail: impl Into<String>) {
        self.core.events.publish(CoreEvent::JobProgress {
            job_id: self.job.id,
            run_id: self.run_id,
            status: "running".into(),
            detail: Some(detail.into()),
        });
    }

    /// Execute an ephemeral agent turn scoped to this job run using `self.interaction`
    /// (`HeadlessInteractionDelegate`), `self.descriptor`, and `self.cancel`.
    pub async fn run_turn(
        &self,
        step_tag: &str,
        system_prompt: impl Into<String>,
        user_prompt: impl Into<String>,
        max_iterations: u32,
    ) -> Result<String, String> {
        let mut cfg = AgentTurnConfig::new(
            format!("job-{}-run-{}", self.job.id, self.run_id),
            format!("job-{}-run-{}-{step_tag}", self.job.id, self.run_id),
            self.descriptor.clone(),
        );
        cfg.profile = ToolModeProfile::Job;
        cfg.workdir = self.workdir.clone();
        cfg.max_iterations = max_iterations;

        self.core
            .run_ephemeral(
                cfg,
                system_prompt,
                user_prompt,
                self.interaction.clone(),
                None,
                self.cancel.clone(),
            )
            .await
            .map(|r| r.final_answer)
            .map_err(|e| e.to_string())
    }

    /// Execute an ephemeral agent turn scoped to a specific allowlist of tool names.
    pub async fn run_turn_with_tools(
        &self,
        step_tag: &str,
        system_prompt: impl Into<String>,
        user_prompt: impl Into<String>,
        max_iterations: u32,
        tool_names: &[&str],
    ) -> Result<String, String> {
        let mut cfg = AgentTurnConfig::new(
            format!("job-{}-run-{}", self.job.id, self.run_id),
            format!("job-{}-run-{}-{step_tag}", self.job.id, self.run_id),
            self.descriptor.clone(),
        );
        cfg.profile = ToolModeProfile::Job;
        cfg.workdir = self.workdir.clone();
        cfg.max_iterations = max_iterations;
        let allow: std::collections::HashSet<String> =
            tool_names.iter().map(|s| (*s).to_string()).collect();
        let policy = crate::tools::ToolPolicy {
            tier: self.descriptor.capability_tier,
            profile: ToolModeProfile::Job,
            allowlist: Some(allow),
            loaded_families: std::collections::HashSet::new(),
            external_available: false,
        };
        cfg.override_tools = Some(self.core.tools.offered_definitions(&policy));

        self.core
            .run_ephemeral(
                cfg,
                system_prompt,
                user_prompt,
                self.interaction.clone(),
                None,
                self.cancel.clone(),
            )
            .await
            .map(|r| r.final_answer)
            .map_err(|e| e.to_string())
    }

    /// Execute a single tool-less turn (used by JSON pickers like `email_digest` and `news_digest`).
    pub async fn run_toolless_turn(
        &self,
        step_tag: &str,
        system_prompt: impl Into<String>,
        user_prompt: impl Into<String>,
    ) -> Result<String, String> {
        let mut cfg = AgentTurnConfig::new(
            format!("job-{}-run-{}", self.job.id, self.run_id),
            format!("job-{}-run-{}-{step_tag}", self.job.id, self.run_id),
            self.descriptor.clone(),
        );
        cfg.profile = ToolModeProfile::Job;
        cfg.workdir = self.workdir.clone();
        cfg.max_iterations = 1;
        cfg.thinking_enabled = false;
        cfg.override_tools = Some(Vec::new());

        self.core
            .run_ephemeral(
                cfg,
                system_prompt,
                user_prompt,
                self.interaction.clone(),
                None,
                self.cancel.clone(),
            )
            .await
            .map(|r| r.final_answer)
            .map_err(|e| e.to_string())
    }

    /// Execute an ephemeral agent turn returning the full [`crate::agent::AgentTurnResult`]
    /// (including `iterations`, `usage`, and `messages`) with optional tool allowlist,
    /// extra tool schemas, and `force_final_tool`.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_turn_detailed(
        &self,
        step_tag: &str,
        system_prompt: impl Into<String>,
        user_prompt: impl Into<String>,
        max_iterations: u32,
        tool_names: Option<&[&str]>,
        extra_tools: Vec<crate::tools::ToolDefinition>,
        force_final_tool: Option<String>,
    ) -> Result<crate::agent::AgentTurnResult, String> {
        let mut cfg = AgentTurnConfig::new(
            format!("job-{}-run-{}", self.job.id, self.run_id),
            format!("job-{}-run-{}-{step_tag}", self.job.id, self.run_id),
            self.descriptor.clone(),
        );
        cfg.profile = ToolModeProfile::Job;
        cfg.workdir = self.workdir.clone();
        cfg.max_iterations = max_iterations;
        cfg.force_final_tool = force_final_tool;
        if let Some(names) = tool_names {
            let allow: std::collections::HashSet<String> =
                names.iter().map(|s| (*s).to_string()).collect();
            let policy = crate::tools::ToolPolicy {
                tier: self.descriptor.capability_tier,
                profile: ToolModeProfile::Job,
                allowlist: Some(allow),
                loaded_families: std::collections::HashSet::new(),
                external_available: self.core.external_delegate().is_some(),
            };
            let mut defs = self.core.tools.offered_definitions(&policy);
            defs.extend(extra_tools);
            cfg.override_tools = Some(defs);
        } else if !extra_tools.is_empty() {
            let policy = crate::tools::ToolPolicy {
                tier: self.descriptor.capability_tier,
                profile: ToolModeProfile::Job,
                allowlist: None,
                loaded_families: std::collections::HashSet::new(),
                external_available: self.core.external_delegate().is_some(),
            };
            let mut defs = self.core.tools.offered_definitions(&policy);
            defs.extend(extra_tools);
            cfg.override_tools = Some(defs);
        }

        self.core
            .run_ephemeral(
                cfg,
                system_prompt,
                user_prompt,
                self.interaction.clone(),
                self.core.external_delegate(),
                self.cancel.clone(),
            )
            .await
            .map_err(|e| e.to_string())
    }

    /// Build a [`crate::tools::ToolExecContext`] scoped to this pipeline run so
    /// pipelines can invoke native tools (e.g. `generate_image`, `generate_video`,
    /// `run_python`, `fs_write_text`) directly and headlessly.
    pub fn tool_exec_ctx(&self, step_tag: &str) -> crate::tools::ToolExecContext {
        crate::tools::ToolExecContext {
            session_id: format!("job-{}-run-{}", self.job.id, self.run_id),
            turn_id: format!("job-{}-run-{}-{step_tag}", self.job.id, self.run_id),
            profile: ToolModeProfile::Job,
            pty_session: None,
            workdir: self.workdir.clone(),
            db: Some(self.core.db.clone()),
            bus: self.core.events.clone(),
            redactor: self.core.redactor.clone(),
            screen: self.core.screen.clone(),
            interaction: self.interaction.clone(),
            external: self.core.external_delegate(),
            cancel: self.cancel.clone(),
        }
    }
}

/// Convert an [`crate::agent::AgentTurnResult`] + elapsed ms into persisted [`crate::db::StepStats`].
pub fn step_stats_from_turn(
    res: &crate::agent::AgentTurnResult,
    total_ms: i64,
) -> crate::db::StepStats {
    let prompt = res
        .last_usage
        .as_ref()
        .map(|u| u.prompt_tokens as i64)
        .unwrap_or(0);
    let completion = res
        .last_usage
        .as_ref()
        .map(|u| u.completion_tokens as i64)
        .unwrap_or(0);
    crate::db::StepStats {
        tokens_prompt: prompt,
        tokens_completion: completion,
        tokens_reasoning: 0,
        tokens_reasoning_exact: false,
        peak_prompt_tokens: prompt,
        model_calls: res.iterations.max(1) as i64,
        reasoning_ms: 0,
        total_ms: total_ms.max(0),
        turn_stats: None,
        trim_events: 0,
        pressure_max: None,
    }
}

/// Strip `<think>...</think>` blocks that reasoning models may emit in content.
fn strip_think_blocks(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("<think>") {
        out.push_str(&rest[..start]);
        let after = &rest[start + "<think>".len()..];
        if let Some(end) = after.find("</think>") {
            rest = &after[end + "</think>".len()..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

/// Extract a JSON object `{"items":[...]}` from a model reply (stripping thinking blocks,
/// markdown code fences, and surrounding prose).
pub(crate) fn extract_picked_items(raw: &str) -> Vec<Value> {
    let cleaned = strip_think_blocks(raw);
    let trimmed = cleaned.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        if let Some(arr) = v.get("items").and_then(|a| a.as_array()) {
            return arr.clone();
        }
    }
    for (idx, ch) in trimmed.char_indices() {
        if ch != '{' {
            continue;
        }
        let mut de = serde_json::Deserializer::from_str(&trimmed[idx..]).into_iter::<Value>();
        if let Some(Ok(v)) = de.next() {
            if let Some(arr) = v.get("items").and_then(|a| a.as_array()) {
                return arr.clone();
            }
        }
    }
    Vec::new()
}

pub async fn dispatch_pipeline(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    match ctx.job.job_type.as_str() {
        "research" => research::run(ctx).await,
        "email_digest" => email_digest::run(ctx).await,
        "email_research" => email_research::run(ctx).await,
        "news_digest" => news_digest::run(ctx).await,
        "camera_digest" => camera_digest::run(ctx).await,
        "github_requests" => github_requests::run(ctx).await,
        "notebook_refresh" => notebook_refresh::run(ctx).await,
        "audit" => audit::run(ctx).await,
        "autonomous_coding" => autonomous_coding::run(ctx).await,
        "guided_planning" => guided_planning::run(ctx).await,
        "asset_generation" => asset_generation::run(ctx).await,
        "model_generation" => model_generation::run(ctx).await,
        "video_sequence" => video_sequence::run(ctx).await,
        other => Err(format!("Unsupported Rust job pipeline: {other}")),
    }
}
