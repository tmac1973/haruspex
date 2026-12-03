//! The 8 unattended/scheduled job pipelines ported to `haruspex-core`.

pub mod audit;
pub mod camera_digest;
pub mod email_digest;
pub mod email_research;
pub mod github_requests;
pub mod news_digest;
pub mod notebook_refresh;
pub mod research;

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

/// The 8 unattended/scheduled job types executed by the Rust job runner & scheduler.
pub const RUST_OWNED_JOB_TYPES: &[&str] = &[
    "research",
    "email_digest",
    "email_research",
    "news_digest",
    "camera_digest",
    "github_requests",
    "notebook_refresh",
    "audit",
];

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
        other => Err(format!("Unsupported Rust job pipeline: {other}")),
    }
}
