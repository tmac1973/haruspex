//! Job pipelines that run in `haruspex-core`, with no WebView: one per type
//! in [`RUST_OWNED_JOB_TYPES`], which is every job type there is.

pub mod asset_generation;
pub mod audit;
pub mod autonomous_coding;
pub mod backup;
pub mod camera_digest;
pub mod card_result;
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

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;

use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::agent::{AgentTurnConfig, AgentTurnResult, EndTurnWhen};
use crate::core::HaruspexCore;
use crate::db::{JobWithSteps, StepStats};
use crate::events::CoreEvent;
use crate::inference::{BackendDescriptor, ModelCapabilityTier, SamplingParams, SamplingSource};
use crate::jobs::chain_model::ModelColumns;
use crate::jobs::output::JobRunOutput;
use crate::settings::SettingsSection;
use crate::sync_util::LockExt;
use crate::time_util::now_ms;
use crate::tools::native::job_scope::JobTurnScope;
use crate::tools::{InteractionDelegate, ToolDefinition, ToolExecContext, ToolModeProfile};

/// The job types the Rust runner runs. `src/lib/agent/jobs/rustBridge.ts`
/// holds the same list, and `scripts/check-constants.mjs` fails when the two
/// differ.
pub const RUST_OWNED_JOB_TYPES: &[&str] = &[
    "research",
    "email_digest",
    "news_digest",
    "email_research",
    "audit",
    "notebook_refresh",
    "camera_digest",
    "autonomous_coding",
    "github_requests",
    "guided_planning",
    "asset_generation",
    "model_generation",
    "video_sequence",
    "backup",
];

pub fn is_rust_owned_job_type(job_type: &str) -> bool {
    RUST_OWNED_JOB_TYPES.contains(&job_type)
}

/// The step rows a run of `job` starts with, in order. `Err` when the job
/// can't run as it stands.
pub fn plan_step_prompts(job: &JobWithSteps) -> Result<Vec<String>, String> {
    match job.job_type.as_str() {
        "research" => {
            if job.steps.is_empty() {
                return Err("This job has no steps.".into());
            }
            Ok(job.steps.iter().map(|s| s.prompt.clone()).collect())
        }
        "email_digest" | "news_digest" => Ok(vec!["Fetch".into(), "Pick".into()]),
        "github_requests" => Ok(github_requests::plan_step_prompts()),
        "email_research" => Ok(email_research::plan_step_prompts()),
        "notebook_refresh" => Ok(notebook_refresh::plan_step_prompts()),
        "camera_digest" => Ok(camera_digest::plan_step_prompts()),
        "audit" => Ok(audit::plan_step_prompts(job)),
        "guided_planning" => Ok(guided_planning::plan_step_prompts(job)),
        "asset_generation" => Ok(asset_generation::plan_step_prompts()),
        "model_generation" => Ok(model_generation::stages::plan_step_prompts()),
        "autonomous_coding" => Ok(autonomous_coding::plan_step_prompts()),
        "video_sequence" => Ok(video_sequence::stages::plan_step_prompts()),
        "backup" => Ok(backup::plan_step_prompts()),
        _ if job.steps.is_empty() => Ok(vec![format!("Run {} job", job.job_type)]),
        _ => Ok(job.steps.iter().map(|s| s.prompt.clone()).collect()),
    }
}

/// What a pipeline hands back to the runner when it ends without an error.
#[derive(Debug, Default)]
pub struct PipelineOutcome {
    /// The JSON stored as the run's result; `None` for a type that stores none.
    pub result: Option<Value>,
    /// Step 0's output, for a pipeline that did not mark its own steps.
    pub fallback_step_output: Option<String>,
}

impl PipelineOutcome {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn with_result(result: Value) -> Self {
        Self {
            result: Some(result),
            fallback_step_output: None,
        }
    }
}

impl From<JobRunOutput> for PipelineOutcome {
    fn from(output: JobRunOutput) -> Self {
        let step_output = if output.markdown.trim().is_empty() {
            output.summary.clone()
        } else {
            output.markdown.clone()
        };
        Self {
            result: serde_json::to_value(&output).ok(),
            fallback_step_output: Some(step_output),
        }
    }
}

/// Which tools a job turn is offered.
pub enum TurnTools<'a> {
    /// Everything the Job profile offers.
    Profile,
    /// Only these, of what the Job profile offers.
    Only(&'a [&'a str]),
    /// None.
    None,
}

/// The tools a job stage gets when it should look at the project but never
/// change it (`PROJECT_READ_TOOLS`). A stage adds `recall_result` and its own
/// submit tool as extra tools.
pub const PROJECT_READ_TOOLS: &[&str] = &["fs_read_text", "fs_list_dir", "code_grep", "code_glob"];

/// Tool rounds a job turn takes when its pipeline names no limit.
pub const DEFAULT_TURN_ITERATIONS: u32 = 10;

/// One model turn of a job run. See [`PipelineContext::run`].
pub struct TurnSpec<'a> {
    pub step_tag: &'a str,
    pub system_prompt: String,
    pub user_prompt: String,
    pub max_iterations: u32,
    pub tools: TurnTools<'a>,
    /// Schemas offered on top of `tools` that no registry tool backs.
    pub extra_tools: Vec<ToolDefinition>,
    pub force_final_tool: Option<String>,
    /// `Some(false)` turns reasoning off whatever the job says. `None` takes
    /// the job's choice, and Settings → Inference when the job inherits.
    pub thinking: Option<bool>,
    /// The turn runs as Deep research: its tools get the deeper limits.
    pub deep_research: bool,
    /// The folder the turn works in, when not the job's own (a GitHub
    /// request's worktree).
    pub workdir: Option<PathBuf>,
    /// The only folder (or file) the turn may write, relative to its working
    /// folder: a write anywhere else is refused (`JobTurnScope::write_refusal`). The turn's commands then
    /// run by a job's rules too, unattended (`JobTurnScope::run_command`).
    pub write_root: Option<String>,
    /// The model the turn runs on instead of the job's (a stage's own model,
    /// `chain_model::stage_model`). Only the backend changes: the job's
    /// reasoning and sampling choices still hold.
    pub model: Option<ModelColumns>,
    /// Ends the turn after a tool batch when it says so (`endTurnWhen`).
    pub end_turn_when: Option<EndTurnWhen>,
}

impl<'a> TurnSpec<'a> {
    pub fn new(
        step_tag: &'a str,
        system_prompt: impl Into<String>,
        user_prompt: impl Into<String>,
    ) -> Self {
        Self {
            step_tag,
            system_prompt: system_prompt.into(),
            user_prompt: user_prompt.into(),
            max_iterations: DEFAULT_TURN_ITERATIONS,
            tools: TurnTools::Profile,
            extra_tools: Vec::new(),
            force_final_tool: None,
            thinking: None,
            deep_research: false,
            workdir: None,
            write_root: None,
            model: None,
            end_turn_when: None,
        }
    }
}

/// The spec of a turn whose reply is read as data: no tools, one call, no reasoning.
pub fn toolless_spec<'a>(
    step_tag: &'a str,
    system_prompt: impl Into<String>,
    user_prompt: impl Into<String>,
) -> TurnSpec<'a> {
    let mut spec = TurnSpec::new(step_tag, system_prompt, user_prompt);
    spec.max_iterations = 1;
    spec.tools = TurnTools::None;
    spec.thinking = Some(false);
    spec
}

/// The error a pipeline returns when its run was cancelled.
pub const CANCELLED: &str = "Cancelled";

/// Execution context passed to every Rust job pipeline.
pub struct PipelineContext {
    pub core: Arc<HaruspexCore>,
    /// Whose job this is: its tables, folders and events.
    pub scope: crate::scope::UserScope,
    pub job: JobWithSteps,
    pub run_id: i64,
    pub descriptor: BackendDescriptor,
    pub workdir: Option<PathBuf>,
    pub interaction: Arc<dyn InteractionDelegate>,
    pub write_guard: Arc<crate::code::CodeWriteGuard>,
    pub cancel: CancellationToken,
    /// Where this run's commands run: its owner's
    /// (`HaruspexCore::command_reach_for`), decided when it starts.
    pub command_reach: crate::tools::reach::CommandReach,
    /// The step in flight, for the runner to close when the pipeline fails.
    live_step: AtomicI64,
    /// Whether the pipeline marked any step itself.
    steps_marked: AtomicBool,
    /// What the step in flight had done when the pipeline failed.
    failure_output: std::sync::Mutex<Option<String>>,
    /// The runner this run is on, for a pipeline that starts a chained run.
    runner: Option<crate::jobs::JobRunner>,
    /// The last progress line and checklist sent, so each event carries both.
    live: std::sync::Mutex<LiveProgress>,
}

/// What the window shows on a running step.
#[derive(Default)]
struct LiveProgress {
    detail: Option<String>,
    checklist: Option<Vec<crate::events::ChecklistEntry>>,
}

impl PipelineContext {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        core: Arc<HaruspexCore>,
        scope: crate::scope::UserScope,
        job: JobWithSteps,
        run_id: i64,
        descriptor: BackendDescriptor,
        interaction: Arc<dyn InteractionDelegate>,
        write_guard: Arc<crate::code::CodeWriteGuard>,
        cancel: CancellationToken,
    ) -> Self {
        let workdir = (!job.working_dir.trim().is_empty()).then(|| PathBuf::from(&job.working_dir));
        let command_reach = core.command_reach_for(scope.user_id());
        Self {
            command_reach,
            core,
            scope,
            job,
            run_id,
            descriptor,
            workdir,
            interaction,
            write_guard,
            cancel,
            live_step: AtomicI64::new(0),
            steps_marked: AtomicBool::new(false),
            failure_output: std::sync::Mutex::new(None),
            runner: None,
            live: std::sync::Mutex::new(LiveProgress::default()),
        }
    }

    /// The computer's command runner as this run may use it: for a server
    /// user who isn't an admin, one that holds every command to their
    /// folders, or runs none (`tools::reach::host_for`). A pipeline's own
    /// commands (git, checks) go through this, never `core.tools`'s.
    pub fn command_host(&self) -> Option<Arc<dyn crate::tools::CommandHost>> {
        crate::tools::reach::host_for(&self.command_reach, self.core.tools.command_host())
    }

    /// The host's image models, keeping what they make in this run's
    /// owner's tables.
    pub fn job_images(&self) -> Option<Arc<dyn crate::job_images::JobImageHost>> {
        self.core.job_images(&self.scope)
    }

    /// The host's video models, for this run's owner.
    pub fn job_video(&self) -> Option<Arc<dyn crate::job_video::JobVideoHost>> {
        self.core.job_video(&self.scope)
    }

    /// The host's music and speech, for this run's owner.
    pub fn job_sound(&self) -> Option<Arc<dyn crate::job_media::JobSoundHost>> {
        self.core.job_sound(&self.scope)
    }

    /// The host's video and audio commands, for this run's owner.
    pub fn job_media(&self) -> Option<Arc<dyn crate::job_media::JobMediaHost>> {
        self.core.job_media(&self.scope)
    }

    /// The runner this run is on, so the pipeline can start a chained run.
    pub fn with_runner(mut self, runner: crate::jobs::JobRunner) -> Self {
        self.runner = Some(runner);
        self
    }

    /// Start a run of job `job_id`, chained from this one. Its id.
    pub fn start_chained_run(&self, job_id: i64) -> Result<i64, String> {
        self.runner
            .as_ref()
            .ok_or("this run can't start another")?
            .run_now(&self.scope, job_id, "chained")
    }

    /// Stop this user's run `run_id`. Whether it was running here.
    pub fn cancel_run(&self, run_id: i64) -> bool {
        self.runner
            .as_ref()
            .is_some_and(|r| r.cancel_run(self.scope.user_id(), run_id))
    }

    /// Keep what the step in flight had done, for the runner to store on it
    /// when the pipeline goes on to fail. Empty text is nothing to keep.
    pub fn note_failure_output(&self, output: String) {
        if let Ok(mut slot) = self.failure_output.lock() {
            *slot = Some(output).filter(|o| !o.is_empty());
        }
    }

    /// The output noted with [`Self::note_failure_output`], once.
    pub fn take_failure_output(&self) -> Option<String> {
        self.failure_output
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
    }

    pub fn type_config(&self) -> Value {
        self.job
            .type_config
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or(Value::Null)
    }

    /// A line of progress for the running step.
    pub fn emit_progress(&self, detail: impl Into<String>) {
        let mut live = self.live.lock_or_recover();
        live.detail = Some(detail.into());
        self.publish_live(&live);
    }

    /// The running step's live checklist, until the next step starts.
    pub fn emit_checklist(&self, checklist: Vec<crate::events::ChecklistEntry>) {
        let mut live = self.live.lock_or_recover();
        live.checklist = Some(checklist);
        self.publish_live(&live);
    }

    fn publish_live(&self, live: &LiveProgress) {
        self.scope.events.publish(CoreEvent::JobProgress {
            job_id: self.job.id,
            run_id: self.run_id,
            status: "running".into(),
            detail: live.detail.clone(),
            checklist: live.checklist.clone(),
        });
    }

    /// `Err` once the run was cancelled, for a pipeline to return between stages.
    pub fn check_cancelled(&self) -> Result<(), String> {
        if self.cancel.is_cancelled() {
            Err(CANCELLED.into())
        } else {
            Ok(())
        }
    }

    /// The step the pipeline last started.
    pub fn live_step(&self) -> i64 {
        self.live_step.load(Ordering::SeqCst)
    }

    /// Whether the pipeline marked its own steps. When it did not, the runner
    /// closes step 0 for it.
    pub fn steps_marked(&self) -> bool {
        self.steps_marked.load(Ordering::SeqCst)
    }

    /// Mark step `ordering` running, with the prompt it runs.
    pub fn start_step(&self, ordering: i64, prompt_rendered: &str) {
        self.live.lock_or_recover().checklist = None;
        self.live_step.store(ordering, Ordering::SeqCst);
        self.steps_marked.store(true, Ordering::SeqCst);
        if let Err(e) =
            self.scope
                .db
                .mark_run_step_started(self.run_id, ordering, now_ms(), prompt_rendered)
        {
            log::warn!(
                "jobs: run {} step {ordering} start not saved: {e}",
                self.run_id
            );
        }
    }

    /// Mark step `ordering` succeeded, with its output and what it spent.
    pub fn finish_step(&self, ordering: i64, output: &str, stats: Option<&StepStats>) {
        self.close_step(ordering, "succeeded", Some(output), None, stats);
    }

    /// Close step `ordering` in `status`: `succeeded`, `failed` or `cancelled`.
    pub fn close_step(
        &self,
        ordering: i64,
        status: &str,
        output: Option<&str>,
        error: Option<&str>,
        stats: Option<&StepStats>,
    ) {
        if let Err(e) = self.scope.db.mark_run_step_finished(
            self.run_id,
            ordering,
            status,
            output,
            error,
            now_ms(),
            stats,
        ) {
            log::warn!(
                "jobs: run {} step {ordering} end not saved: {e}",
                self.run_id
            );
        }
    }

    /// The config every turn of this run starts from: the job's model,
    /// working folder, reasoning, sampling and response cap.
    pub(crate) fn turn_config(&self, step_tag: &str) -> AgentTurnConfig {
        self.turn_config_on(step_tag, self.descriptor.clone())
    }

    /// [`Self::turn_config`] on `descriptor` instead of the job's model: the
    /// response cap is that model's, the rest is the job's.
    fn turn_config_on(&self, step_tag: &str, descriptor: BackendDescriptor) -> AgentTurnConfig {
        let context_size = descriptor.context_size;
        let mut cfg = AgentTurnConfig::new(
            format!("job-{}-run-{}", self.job.id, self.run_id),
            format!("job-{}-run-{}-{step_tag}", self.job.id, self.run_id),
            descriptor,
        );
        cfg.profile = ToolModeProfile::Job;
        cfg.workdir = self.workdir.clone();
        cfg.scope = Some(self.scope.clone());
        // Its owner's commands: held to their folders, or none, and no
        // package installs but an admin's.
        cfg.command_reach = self.command_reach.clone();
        match &self.command_reach {
            crate::tools::reach::CommandReach::Own => {}
            crate::tools::reach::CommandReach::Confined(_) => {
                cfg.denied_tools.insert("install_package".into());
            }
            crate::tools::reach::CommandReach::Denied => {
                cfg.denied_tools
                    .extend(crate::tools::reach::command_tools());
            }
        }
        // Thinking and effort are the job's owner's own (`settings::personal`).
        let inference = crate::settings::personal::get_section_value_for(
            &self.core.db,
            &self.scope.db,
            SettingsSection::Inference,
        )
        .ok()
        .flatten();
        let policy = reasoning_policy(
            self.job.model_advanced.as_deref(),
            &cfg.descriptor.model_reasoning,
            inference.as_ref(),
        );
        if let Some(on) = policy.thinking {
            cfg.thinking_enabled = on;
        }
        if let Some(effort) = policy.effort {
            cfg.reasoning_effort = effort;
        }
        cfg.sampling = sampling_policy(self.job.model_advanced.as_deref());
        cfg.max_response_tokens = job_response_cap(inference.as_ref(), context_size);
        cfg
    }

    fn offered(&self, tier: ModelCapabilityTier, allow: Option<&[&str]>) -> Vec<ToolDefinition> {
        let policy = crate::tools::ToolPolicy {
            tier,
            profile: ToolModeProfile::Job,
            allowlist: allow.map(|names| names.iter().map(|s| (*s).to_string()).collect()),
            loaded_families: HashSet::new(),
            external_available: self.core.external_delegate().is_some(),
            defer: None,
        };
        self.core.tools.offered_definitions(&policy)
    }

    /// Run one model turn of this job run: on the job's model (or the
    /// spec's), in its working folder, with its reasoning choice and this
    /// run's delegate and cancel token.
    pub async fn run(&self, spec: TurnSpec<'_>) -> Result<AgentTurnResult, String> {
        let descriptor = match &spec.model {
            Some(cols) => crate::jobs::runner::resolve_columns_descriptor(cols, &self.core),
            None => self.descriptor.clone(),
        };
        let tier = descriptor.capability_tier;
        let mut cfg = self.turn_config_on(spec.step_tag, descriptor);
        cfg.max_iterations = Some(spec.max_iterations);
        cfg.force_final_tool = spec.force_final_tool;
        cfg.end_turn_when = spec.end_turn_when;
        cfg.deep_research = spec.deep_research;
        if let Some(dir) = spec.workdir {
            cfg.workdir = Some(dir);
        }
        if let Some(root) = spec.write_root.filter(|r| !r.trim().is_empty()) {
            cfg.job_scope = Some(Arc::new(JobTurnScope {
                write_root: Some(root),
                ..JobTurnScope::default()
            }));
        }
        if spec.thinking == Some(false) {
            cfg.thinking_enabled = false;
        }
        let base = match spec.tools {
            TurnTools::Profile if spec.extra_tools.is_empty() => None,
            TurnTools::Profile => Some(self.offered(tier, None)),
            TurnTools::Only(names) => Some(self.offered(tier, Some(names))),
            TurnTools::None => Some(Vec::new()),
        };
        cfg.override_tools = base.map(|mut defs| {
            defs.extend(spec.extra_tools);
            defs
        });

        self.core
            .run_ephemeral(
                cfg,
                spec.system_prompt,
                spec.user_prompt,
                self.interaction.clone(),
                None,
                self.cancel.clone(),
            )
            .await
            .map_err(|e| e.to_string())
    }

    /// A turn with everything the Job profile offers; its final answer.
    pub async fn run_turn(
        &self,
        step_tag: &str,
        system_prompt: impl Into<String>,
        user_prompt: impl Into<String>,
        max_iterations: u32,
    ) -> Result<String, String> {
        let mut spec = TurnSpec::new(step_tag, system_prompt, user_prompt);
        spec.max_iterations = max_iterations;
        self.run(spec).await.map(|r| r.final_answer)
    }

    /// A turn offered only `tool_names`; its final answer.
    pub async fn run_turn_with_tools(
        &self,
        step_tag: &str,
        system_prompt: impl Into<String>,
        user_prompt: impl Into<String>,
        max_iterations: u32,
        tool_names: &[&str],
    ) -> Result<String, String> {
        let mut spec = TurnSpec::new(step_tag, system_prompt, user_prompt);
        spec.max_iterations = max_iterations;
        spec.tools = TurnTools::Only(tool_names);
        self.run(spec).await.map(|r| r.final_answer)
    }

    /// One model call with no tools and reasoning off; its final answer.
    pub async fn run_toolless_turn(
        &self,
        step_tag: &str,
        system_prompt: impl Into<String>,
        user_prompt: impl Into<String>,
    ) -> Result<String, String> {
        self.run(toolless_spec(step_tag, system_prompt, user_prompt))
            .await
            .map(|r| r.final_answer)
    }

    /// A [`ToolExecContext`] for this run, for a pipeline that calls a tool
    /// itself rather than through a model turn.
    pub fn tool_exec_ctx(&self, step_tag: &str) -> ToolExecContext {
        ToolExecContext {
            descriptor: Some(self.descriptor.clone()),
            user_images: Vec::new(),
            user_audio: Vec::new(),
            session_id: format!("job-{}-run-{}", self.job.id, self.run_id),
            turn_id: format!("job-{}-run-{}-{step_tag}", self.job.id, self.run_id),
            profile: ToolModeProfile::Job,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir: self.workdir.clone(),
            db: Some(self.core.db.clone()),
            user_db: Some(self.scope.db.clone()),
            user_paths: Some(self.scope.paths.clone()),
            bus: self.scope.events.clone(),
            redactor: self.core.redactor.clone(),
            screen: self.core.screen.clone(),
            interaction: self.interaction.clone(),
            external: self.core.external_delegate(),
            cancel: self.cancel.clone(),
        }
    }
}

/// A job's reasoning choice for its turns.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ReasoningPolicy {
    /// `None` leaves the turn's default.
    pub thinking: Option<bool>,
    pub effort: Option<String>,
}

/// Resolve a job's `model_advanced` JSON against its model and Settings →
/// Inference: the job's own choice where it made one, then the model's own
/// (`model`, saved with it in Settings), then Model defaults.
pub fn reasoning_policy(
    model_advanced: Option<&str>,
    model: &crate::inference::ModelReasoning,
    inference: Option<&Value>,
) -> ReasoningPolicy {
    let advanced: Value = model_advanced
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let reasoning = advanced.get("reasoning");
    // An older row stores the mode alone, as a string.
    let mode = reasoning
        .and_then(|r| r.as_str().or_else(|| r.get("mode").and_then(Value::as_str)))
        .unwrap_or("inherit");
    let job_effort = reasoning
        .and_then(|r| r.get("effort"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let setting = |key: &str| inference.and_then(|v| v.get(key));
    ReasoningPolicy {
        thinking: match mode {
            "on" => Some(true),
            "off" => Some(false),
            _ => model
                .thinking
                .or_else(|| setting("thinkingEnabled").and_then(Value::as_bool)),
        },
        effort: job_effort
            .or(model.effort.as_deref())
            .or_else(|| {
                setting("reasoningEffort")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            })
            .map(String::from),
    }
}

/// A job's sampling choice, from its `model_advanced` JSON: the server's own
/// values, the app's profile (the default), or the job's hand-set ones.
/// Mirrors `parseSampling` in `modelAdvanced.ts`: only a finite number
/// survives, so a malformed value is left to the server and never sent.
pub fn sampling_policy(model_advanced: Option<&str>) -> SamplingSource {
    let advanced: Value = model_advanced
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let Some(sampling) = advanced.get("sampling") else {
        return SamplingSource::Profile;
    };
    match sampling.get("source").and_then(Value::as_str) {
        Some("server") => SamplingSource::Server,
        Some("custom") => {
            let number = |key: &str| {
                sampling
                    .get("params")
                    .and_then(|p| p.get(key))
                    .and_then(Value::as_f64)
                    .filter(|n| n.is_finite())
            };
            SamplingSource::Custom(SamplingParams {
                temperature: number("temperature"),
                top_p: number("top_p"),
                top_k: number("top_k")
                    .filter(|n| *n >= 0.0)
                    .map(|n| n.round() as u32),
                min_p: number("min_p"),
                presence_penalty: number("presence_penalty"),
            })
        }
        _ => SamplingSource::Profile,
    }
}

pub use crate::agent::response_room::scaled_response_cap as job_response_cap;

/// What one turn spent, as a step's stored stats.
pub fn step_stats_from_turn(res: &AgentTurnResult, total_ms: i64) -> StepStats {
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
    StepStats {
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

/// `a` and `b` together: two turns of one step.
pub fn add_step_stats(a: &StepStats, b: &StepStats) -> StepStats {
    StepStats {
        tokens_prompt: a.tokens_prompt + b.tokens_prompt,
        tokens_completion: a.tokens_completion + b.tokens_completion,
        tokens_reasoning: a.tokens_reasoning + b.tokens_reasoning,
        tokens_reasoning_exact: a.tokens_reasoning_exact && b.tokens_reasoning_exact,
        peak_prompt_tokens: a.peak_prompt_tokens.max(b.peak_prompt_tokens),
        model_calls: a.model_calls + b.model_calls,
        reasoning_ms: a.reasoning_ms + b.reasoning_ms,
        total_ms: a.total_ms + b.total_ms,
        turn_stats: None,
        trim_events: a.trim_events + b.trim_events,
        pressure_max: a.pressure_max.clone().or_else(|| b.pressure_max.clone()),
    }
}

/// `raw` without the `<think>...</think>` blocks a reasoning model may put in
/// its content.
pub(crate) fn strip_think_blocks(raw: &str) -> String {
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

/// Run `ctx.job`'s pipeline. The runner calls this only for a type it owns,
/// or in a test, one it was told to allow.
pub async fn dispatch_pipeline(ctx: &PipelineContext) -> Result<PipelineOutcome, String> {
    match ctx.job.job_type.as_str() {
        "research" => research::run(ctx).await,
        "email_digest" => email_digest::run(ctx).await,
        "news_digest" => news_digest::run(ctx).await,
        "email_research" => email_research::run(ctx).await,
        "camera_digest" => camera_digest::run(ctx).await,
        "github_requests" => github_requests::run(ctx).await,
        "notebook_refresh" => notebook_refresh::run(ctx).await,
        "audit" => audit::run(ctx).await,
        "autonomous_coding" => autonomous_coding::run(ctx).await,
        "guided_planning" => guided_planning::run(ctx).await,
        "asset_generation" => asset_generation::run(ctx).await,
        "model_generation" => model_generation::run(ctx).await,
        "video_sequence" => video_sequence::run(ctx).await,
        "backup" => backup::run(ctx).await,
        other => Err(format!("Unsupported Rust job pipeline: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_job_that_inherits_takes_the_inference_settings() {
        let settings = json!({ "thinkingEnabled": false, "reasoningEffort": "low" });
        assert_eq!(
            reasoning_policy(None, &Default::default(), Some(&settings)),
            ReasoningPolicy {
                thinking: Some(false),
                effort: Some("low".into())
            }
        );
    }

    #[test]
    fn a_models_own_reasoning_sits_between_the_job_and_the_settings() {
        let settings = json!({ "thinkingEnabled": true, "reasoningEffort": "max" });
        let model = crate::inference::ModelReasoning {
            thinking: Some(false),
            effort: Some("medium".into()),
        };
        assert_eq!(
            reasoning_policy(None, &model, Some(&settings)),
            ReasoningPolicy {
                thinking: Some(false),
                effort: Some("medium".into())
            }
        );
        let advanced = json!({ "reasoning": { "mode": "on", "effort": "low" } }).to_string();
        assert_eq!(
            reasoning_policy(Some(&advanced), &model, Some(&settings)),
            ReasoningPolicy {
                thinking: Some(true),
                effort: Some("low".into())
            }
        );
    }

    #[test]
    fn a_jobs_own_reasoning_choice_outranks_the_settings() {
        let settings = json!({ "thinkingEnabled": false, "reasoningEffort": "low" });
        let advanced = json!({ "reasoning": { "mode": "on", "effort": "high" } }).to_string();
        assert_eq!(
            reasoning_policy(Some(&advanced), &Default::default(), Some(&settings)),
            ReasoningPolicy {
                thinking: Some(true),
                effort: Some("high".into())
            }
        );
        // The older shape: the mode alone, as a string.
        assert_eq!(
            reasoning_policy(Some(r#"{"reasoning":"off"}"#), &Default::default(), None).thinking,
            Some(false)
        );
    }

    #[test]
    fn a_jobs_sampling_source_is_read_from_its_model_settings() {
        assert_eq!(sampling_policy(None), SamplingSource::Profile);
        assert_eq!(sampling_policy(Some("not json")), SamplingSource::Profile);
        assert_eq!(
            sampling_policy(Some(r#"{"sampling":{"source":"profile"}}"#)),
            SamplingSource::Profile
        );
        assert_eq!(
            sampling_policy(Some(r#"{"sampling":{"source":"server"}}"#)),
            SamplingSource::Server
        );
        // Only a finite number survives; the rest is left to the server.
        let custom = json!({ "sampling": { "source": "custom", "params": {
            "temperature": 0.3, "top_p": "0.9", "top_k": 40.0, "min_p": null
        } } })
        .to_string();
        assert_eq!(
            sampling_policy(Some(&custom)),
            SamplingSource::Custom(SamplingParams {
                temperature: Some(0.3),
                top_k: Some(40),
                ..SamplingParams::default()
            })
        );
        // Custom with nothing set sends nothing.
        assert_eq!(
            sampling_policy(Some(r#"{"sampling":{"source":"custom"}}"#)),
            SamplingSource::Custom(SamplingParams::default())
        );
    }

    #[test]
    fn a_job_response_cap_scales_with_the_window_and_stays_under_half_of_it() {
        // A 32K window: an eighth is under the 8K default.
        assert_eq!(job_response_cap(None, 32_768), 8_192);
        // 128K: an eighth. 256K and over: the 32K limit.
        assert_eq!(job_response_cap(None, 131_072), 16_384);
        assert_eq!(job_response_cap(None, 262_144), 32_768);
        assert_eq!(job_response_cap(None, 1_000_000), 32_768);
        // A setting over the scaled value stands; one under it is raised.
        let big = json!({ "maxResponseTokens": 60_000 });
        assert_eq!(job_response_cap(Some(&big), 262_144), 60_000);
        let small = json!({ "maxResponseTokens": 2_048 });
        assert_eq!(job_response_cap(Some(&small), 262_144), 32_768);
        assert_eq!(job_response_cap(Some(&small), 32_768), 4_096);
        // Never over half the window, and a window of unknown size changes nothing.
        assert_eq!(job_response_cap(Some(&big), 16_384), 8_192);
        assert_eq!(job_response_cap(Some(&big), 0), 60_000);
    }

    #[test]
    fn with_nothing_stored_the_turn_keeps_its_defaults() {
        assert_eq!(
            reasoning_policy(None, &Default::default(), None),
            ReasoningPolicy::default()
        );
        assert_eq!(
            reasoning_policy(Some("not json"), &Default::default(), None),
            ReasoningPolicy::default()
        );
    }
}
