//! Background job runner inside `haruspex-core`: manages run lifecycle,
//! DB persistence, `KeepAwakeGuard`, per-job backend overrides, exclusivity
//! (same-job, working-dir, and `1×` / Lean Mode serialization), cancellation,
//! and `CoreEvent::JobProgress` emissions.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::core::HaruspexCore;
use crate::db::JobWithSteps;
use crate::events::CoreEvent;
use crate::inference::{
    resolve_backend_descriptor, BackendDescriptor, BackendOverride, ModelCapabilityTier,
    ResolveDescriptorInput,
};
use crate::jobs::pipelines::{dispatch_pipeline, is_rust_owned_job_type, PipelineContext};
use crate::sync_util::LockExt;
use crate::time_util::now_ms;
use crate::tools::{HeadlessInteractionDelegate, InteractionDelegate};

/// Snapshot of an in-flight (queued or running) Rust-owned job run.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ActiveJobRun {
    #[ts(type = "number")]
    pub job_id: i64,
    #[ts(type = "number")]
    pub run_id: i64,
    pub job_type: String,
    pub status: String,
    #[ts(type = "number")]
    pub started_at: i64,
    #[ts(optional = nullable)]
    pub detail: Option<String>,
}

struct ActiveEntry {
    job_id: i64,
    run_id: i64,
    job_type: String,
    working_dir: Option<String>,
    status: String,
    started_at: i64,
    detail: Option<String>,
    cancel: CancellationToken,
    running: bool,
    priority: u8,
}

fn trigger_priority(trigger: &str) -> u8 {
    match trigger {
        "manual" => 0,
        "chained" => 1,
        "email" | "github" => 2,
        _ => 3,
    }
}

/// Manages execution of Rust-owned unattended job runs backed by [`HaruspexCore`].
pub struct JobRunner {
    core: Arc<HaruspexCore>,
    active: Arc<Mutex<HashMap<i64, ActiveEntry>>>,
    serialize_all: Arc<AtomicBool>,
    write_guard: Arc<crate::code::CodeWriteGuard>,
    /// Optional descriptor override used by tests to point jobs at a mock LLM server.
    test_descriptor_override: Arc<Mutex<Option<BackendDescriptor>>>,
}

impl JobRunner {
    pub fn new(core: Arc<HaruspexCore>) -> Self {
        Self {
            core,
            active: Arc::new(Mutex::new(HashMap::new())),
            serialize_all: Arc::new(AtomicBool::new(false)),
            write_guard: Arc::new(crate::code::CodeWriteGuard::new()),
            test_descriptor_override: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_serialize_all(&self, enabled: bool) {
        self.serialize_all.store(enabled, Ordering::SeqCst);
    }

    pub fn serialize_all(&self) -> bool {
        self.serialize_all.load(Ordering::SeqCst)
    }

    /// Override the resolved [`BackendDescriptor`] for integration tests.
    pub fn set_test_descriptor(&self, descriptor: Option<BackendDescriptor>) {
        *self.test_descriptor_override.lock_or_recover() = descriptor;
    }

    /// Return all currently queued or running Rust-owned job runs.
    pub fn list_active(&self) -> Vec<ActiveJobRun> {
        let guard = self.active.lock_or_recover();
        let mut out: Vec<ActiveJobRun> = guard
            .values()
            .map(|e| ActiveJobRun {
                job_id: e.job_id,
                run_id: e.run_id,
                job_type: e.job_type.clone(),
                status: e.status.clone(),
                started_at: e.started_at,
                detail: e.detail.clone(),
            })
            .collect();
        out.sort_by_key(|r| r.run_id);
        out
    }

    /// Cancel an active or queued run by `run_id`. Returns `true` if found.
    pub fn cancel_run(&self, run_id: i64) -> bool {
        let guard = self.active.lock_or_recover();
        if let Some(entry) = guard.get(&run_id) {
            entry.cancel.cancel();
            true
        } else {
            false
        }
    }

    /// Enqueue and spawn a Rust-owned job run using [`HeadlessInteractionDelegate`].
    pub fn run_now(&self, job_id: i64, trigger: &str) -> Result<i64, String> {
        self.run_now_with_delegate(job_id, trigger, Arc::new(HeadlessInteractionDelegate))
    }

    /// Enqueue and spawn a Rust-owned job run with an explicit per-run [`InteractionDelegate`].
    pub fn run_now_with_delegate(
        &self,
        job_id: i64,
        trigger: &str,
        interaction: Arc<dyn InteractionDelegate>,
    ) -> Result<i64, String> {
        let job = self.core.db.get_job(job_id)?;
        if !is_rust_owned_job_type(&job.job_type) {
            return Err(format!(
                "Job type '{}' is not handled by the Rust job runner",
                job.job_type
            ));
        }

        let step_prompts: Vec<String> = if job.job_type == "audit" {
            let cfg: serde_json::Value = job
                .type_config
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or(serde_json::Value::Null);
            let num_runs = cfg
                .get("num_runs")
                .or_else(|| cfg.get("numRuns"))
                .or_else(|| cfg.get("samples"))
                .and_then(|v| v.as_u64())
                .unwrap_or(3)
                .clamp(1, 20) as usize;
            let mut prompts: Vec<String> = (1..=num_runs)
                .map(|i| format!("Audit sample {i}/{num_runs}"))
                .collect();
            prompts.push("Cluster, verify, and write AUDIT.md".into());
            prompts
        } else if job.steps.is_empty() {
            vec![format!("Run {} job", job.job_type)]
        } else {
            job.steps.iter().map(|s| s.prompt.clone()).collect()
        };
        let run_id = self
            .core
            .db
            .create_job_run(job_id, trigger, &step_prompts)?;

        let cancel = CancellationToken::new();
        let queued_at = now_ms();
        let priority = trigger_priority(trigger);
        {
            let mut guard = self.active.lock_or_recover();
            guard.insert(
                run_id,
                ActiveEntry {
                    job_id,
                    run_id,
                    job_type: job.job_type.clone(),
                    working_dir: if job.working_dir.trim().is_empty() {
                        None
                    } else {
                        Some(job.working_dir.clone())
                    },
                    status: "queued".into(),
                    started_at: queued_at,
                    detail: None,
                    cancel: cancel.clone(),
                    running: false,
                    priority,
                },
            );
        }

        self.core.events.publish(CoreEvent::JobProgress {
            job_id,
            run_id,
            status: "queued".into(),
            detail: None,
        });

        let core = self.core.clone();
        let active = self.active.clone();
        let serialize_all = self.serialize_all.clone();
        let write_guard = self.write_guard.clone();
        let test_desc = self.test_descriptor_override.clone();

        tokio::spawn(async move {
            execute_run_task(
                core,
                active,
                serialize_all,
                write_guard,
                test_desc,
                job,
                run_id,
                priority,
                interaction,
                cancel,
            )
            .await;
        });

        Ok(run_id)
    }
}

fn resolve_job_descriptor(
    job: &JobWithSteps,
    core: &HaruspexCore,
    test_override: &Mutex<Option<BackendDescriptor>>,
) -> BackendDescriptor {
    if let Some(desc) = test_override.lock_or_recover().clone() {
        return desc;
    }

    let per_job_override = job.model_remote_base_url.as_ref().and_then(|url| {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(BackendOverride {
                base_url: trimmed.to_string(),
                api_key: job.model_remote_api_key.clone(),
                api_key_id: job.model_remote_api_key_id.clone(),
                model_id: job.model_remote_model_id.clone(),
                context_size: job.model_remote_context_size.map(|n| n as u32),
                vision_supported: job.model_remote_vision_supported,
                discovered: None,
            })
        }
    });

    if let Some(ov) = per_job_override {
        let input = ResolveDescriptorInput {
            r#override: Some(ov),
            ..Default::default()
        };
        return resolve_backend_descriptor(&input, Some(core.secrets.as_ref()));
    }

    crate::inference::resolve_descriptor_from_db(&core.db, core.secrets.as_ref())
}

fn can_start_now(
    guard: &HashMap<i64, ActiveEntry>,
    run_id: i64,
    job_id: i64,
    working_dir: Option<&str>,
    strict_serial: bool,
    priority: u8,
) -> bool {
    for (other_id, entry) in guard {
        if *other_id == run_id {
            continue;
        }
        if !entry.running {
            // Respect priority queue: let higher-priority queued runs (or earlier
            // same-priority runs when strictly serialized) start first.
            if entry.priority < priority
                || (strict_serial && entry.priority == priority && entry.run_id < run_id)
            {
                return false;
            }
            continue;
        }
        if strict_serial {
            return false;
        }
        if entry.job_id == job_id {
            return false;
        }
        if let (Some(wd), Some(other_wd)) = (working_dir, entry.working_dir.as_deref()) {
            if !wd.trim().is_empty() && wd == other_wd {
                return false;
            }
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
async fn execute_run_task(
    core: Arc<HaruspexCore>,
    active: Arc<Mutex<HashMap<i64, ActiveEntry>>>,
    serialize_all: Arc<AtomicBool>,
    write_guard: Arc<crate::code::CodeWriteGuard>,
    test_override: Arc<Mutex<Option<BackendDescriptor>>>,
    job: JobWithSteps,
    run_id: i64,
    priority: u8,
    interaction: Arc<dyn InteractionDelegate>,
    cancel: CancellationToken,
) {
    let descriptor = resolve_job_descriptor(&job, &core, &test_override);
    let ui_one_at_a_time =
        crate::settings::get_section_value(&core.db, crate::settings::SettingsSection::Ui)
            .ok()
            .flatten()
            .and_then(|v| v.get("jobsOneAtATime").and_then(|b| b.as_bool()))
            .unwrap_or(false);
    let strict_serial = serialize_all.load(Ordering::SeqCst)
        || ui_one_at_a_time
        || descriptor.capability_tier == ModelCapabilityTier::SmallLean;

    // Wait for exclusivity slot (same-job, shared working_dir, or 1x / Lean Mode).
    loop {
        if cancel.is_cancelled() {
            finish_run(
                &core,
                &active,
                job.id,
                run_id,
                "cancelled",
                Some("Cancelled before start"),
            )
            .await;
            return;
        }
        let acquired = {
            let mut guard = active.lock_or_recover();
            if can_start_now(
                &guard,
                run_id,
                job.id,
                (!job.working_dir.trim().is_empty()).then_some(job.working_dir.as_str()),
                strict_serial,
                priority,
            ) {
                if let Some(entry) = guard.get_mut(&run_id) {
                    entry.running = true;
                    entry.status = "running".into();
                    entry.started_at = now_ms();
                }
                true
            } else {
                false
            }
        };
        if acquired {
            break;
        }
        tokio::select! {
            _ = cancel.cancelled() => {
                finish_run(&core, &active, job.id, run_id, "cancelled", Some("Cancelled while queued")).await;
                return;
            }
            _ = tokio::time::sleep(Duration::from_millis(25)) => {}
        }
    }

    let _ = core.keep_awake.acquire().await;
    let started_at = now_ms();
    let _ = core.db.mark_run_started(run_id, started_at);
    let _ = core
        .db
        .mark_run_step_started(run_id, 0, started_at, &job.name);
    let _ = core.db.set_run_environment(
        run_id,
        Some(&descriptor.model_id),
        Some(descriptor.reasoning_supported),
        None,
        Some(descriptor.context_size as i64),
    );
    core.events.publish(CoreEvent::JobProgress {
        job_id: job.id,
        run_id,
        status: "running".into(),
        detail: Some(format!("Running {}", job.job_type)),
    });

    let pctx = PipelineContext {
        core: core.clone(),
        job: job.clone(),
        run_id,
        descriptor,
        workdir: (!job.working_dir.trim().is_empty()).then(|| PathBuf::from(&job.working_dir)),
        interaction,
        write_guard,
        cancel: cancel.clone(),
    };

    let outcome = dispatch_pipeline(&pctx).await;

    match outcome {
        Ok(output) => {
            if let Err(e) = output.persist(&core.db, run_id) {
                log::warn!("jobs: failed to persist run {run_id} result: {e}");
            }
            if job.job_type != "audit" && job.job_type != "research" {
                let step_out = if output.markdown.trim().is_empty() {
                    output.summary.as_str()
                } else {
                    output.markdown.as_str()
                };
                let _ = core.db.mark_run_step_finished(
                    run_id,
                    0,
                    "succeeded",
                    Some(step_out),
                    None,
                    now_ms(),
                    None,
                );
            }
            finish_run(&core, &active, job.id, run_id, "succeeded", None).await;
        }
        Err(err) if cancel.is_cancelled() || err.contains("Cancelled") => {
            let scrubbed = core.redactor.redact(&err);
            let _ = core.db.mark_run_step_finished(
                run_id,
                0,
                "cancelled",
                None,
                Some(&scrubbed),
                now_ms(),
                None,
            );
            finish_run(&core, &active, job.id, run_id, "cancelled", Some(&scrubbed)).await;
        }
        Err(err) => {
            let scrubbed = core.redactor.redact(&err);
            let _ = core.db.mark_run_step_finished(
                run_id,
                0,
                "failed",
                None,
                Some(&scrubbed),
                now_ms(),
                None,
            );
            finish_run(&core, &active, job.id, run_id, "failed", Some(&scrubbed)).await;
        }
    }
}

async fn finish_run(
    core: &HaruspexCore,
    active: &Mutex<HashMap<i64, ActiveEntry>>,
    job_id: i64,
    run_id: i64,
    status: &str,
    error: Option<&str>,
) {
    let finished_at = now_ms();
    let _ = core
        .db
        .mark_run_finished(run_id, status, finished_at, error);
    let any_remaining = {
        let mut guard = active.lock_or_recover();
        guard.remove(&run_id);
        guard.values().any(|e| e.running)
    };
    if !any_remaining {
        let _ = core.keep_awake.release().await;
    }
    core.events.publish(CoreEvent::JobProgress {
        job_id,
        run_id,
        status: status.to_string(),
        detail: error.map(String::from),
    });
}
