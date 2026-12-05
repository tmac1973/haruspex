//! The job runner inside `haruspex-core`: a run's lifecycle, its rows in the
//! database, the queue (one run of a job at a time, one run per working
//! folder, and one run in all under One run at a time or lean mode), the
//! keep-awake hold, cancellation, and `CoreEvent::JobProgress`.
//!
//! It runs the types in `RUST_OWNED_JOB_TYPES` and refuses the rest: those
//! run in the desktop window (see `pipelines`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::core::HaruspexCore;
use crate::db::{Database, JobWithSteps};
use crate::events::CoreEvent;
use crate::inference::{BackendDescriptor, BackendOverride, ModelCapabilityTier};
use crate::jobs::pipelines::{
    dispatch_pipeline, is_rust_owned_job_type, plan_step_prompts, PipelineContext,
    UNPORTED_JOB_TYPES,
};
use crate::jobs::scheduler::is_paused_by_lean;
use crate::settings::{get_section_value, SettingsSection};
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
    /// `"queued"` or `"running"`.
    pub status: String,
    /// What started the run: `manual`, `scheduled`, `chained`, `email`, ...
    pub trigger: String,
    /// When it was queued, then when it started.
    #[ts(type = "number")]
    pub started_at: i64,
}

struct ActiveEntry {
    job_id: i64,
    run_id: i64,
    job_type: String,
    trigger: String,
    working_dir: Option<String>,
    started_at: i64,
    cancel: CancellationToken,
    running: bool,
    priority: u8,
    /// Whether this run keeps the computer awake while it is queued or running.
    holds_awake: bool,
}

/// A run started by hand goes first, then a chain's next stage, then a run
/// something arriving started, then a scheduled one.
fn trigger_priority(trigger: &str) -> u8 {
    match trigger {
        "manual" => 0,
        "chained" => 1,
        "email" | "github" | "watch" => 2,
        _ => 3,
    }
}

/// The job types that run in the background of other work (`background: true`
/// in their TypeScript definition): under Settings → General → Keep the
/// computer awake's default, they don't hold the machine awake.
fn is_background_job_type(job_type: &str) -> bool {
    matches!(
        job_type,
        "email_digest"
            | "news_digest"
            | "email_research"
            | "camera_digest"
            | "github_requests"
            | "notebook_refresh"
    )
}

fn ui_settings(db: &Database) -> Value {
    get_section_value(db, SettingsSection::Ui)
        .ok()
        .flatten()
        .unwrap_or(Value::Null)
}

/// Whether a run of `job_type` holds the computer awake, by Settings →
/// General → Keep the computer awake (`all`, `never`, or all but Home's jobs).
fn holds_awake(ui: &Value, job_type: &str) -> bool {
    match ui.get("jobKeepAwake").and_then(Value::as_str) {
        Some("all") => true,
        Some("never") => false,
        _ => !is_background_job_type(job_type),
    }
}

/// The state every run task shares with the runner.
struct Shared {
    core: Arc<HaruspexCore>,
    active: Mutex<HashMap<i64, ActiveEntry>>,
    /// Woken whenever a run starts or leaves, for queued runs to look again.
    queue_changed: Notify,
    /// Woken when a job's schedule may have changed, for the scheduler to
    /// look for due jobs. Kept here so that whoever holds the runner (the
    /// HTTP API) can reach the scheduler built on it.
    schedule_changed: Arc<Notify>,
    serialize_all: AtomicBool,
    allow_unported: AtomicBool,
    write_guard: Arc<crate::code::CodeWriteGuard>,
    /// A descriptor tests point every run at, in place of the job's model.
    test_descriptor: Mutex<Option<BackendDescriptor>>,
    /// Per job, the follow-up runs its last arrival still has to come.
    arrivals: Mutex<HashMap<i64, Arc<FollowUps>>>,
    /// When follow-up runs may start, counted from the arrival.
    follow_up_delays: Mutex<Vec<Duration>>,
}

/// When follow-up runs may start after something arrived for a job.
const FOLLOW_UP_DELAYS_MIN: [u64; 4] = [2, 5, 15, 30];

/// The follow-ups one arrival started. A newer arrival for the same job
/// replaces them.
#[derive(Default)]
struct FollowUps {
    /// Something arrived while the job was busy: run once it isn't.
    again: AtomicBool,
    cancel: CancellationToken,
}

/// Runs Rust-owned jobs against [`HaruspexCore`].
#[derive(Clone)]
pub struct JobRunner {
    shared: Arc<Shared>,
}

impl JobRunner {
    pub fn new(core: Arc<HaruspexCore>) -> Self {
        Self {
            shared: Arc::new(Shared {
                core,
                active: Mutex::new(HashMap::new()),
                queue_changed: Notify::new(),
                schedule_changed: Arc::new(Notify::new()),
                serialize_all: AtomicBool::new(false),
                allow_unported: AtomicBool::new(false),
                write_guard: Arc::new(crate::code::CodeWriteGuard::new()),
                test_descriptor: Mutex::new(None),
                arrivals: Mutex::new(HashMap::new()),
                follow_up_delays: Mutex::new(
                    FOLLOW_UP_DELAYS_MIN
                        .iter()
                        .map(|minutes| Duration::from_secs(minutes * 60))
                        .collect(),
                ),
            }),
        }
    }

    /// Have the scheduler built on this runner look for due jobs now: a job's
    /// schedule was edited or switched on. Without a scheduler it does nothing.
    pub fn sync_schedule(&self) {
        self.shared.schedule_changed.notify_one();
    }

    /// What [`JobRunner::sync_schedule`] wakes; the scheduler waits on it.
    pub(crate) fn schedule_changed(&self) -> Arc<Notify> {
        self.shared.schedule_changed.clone()
    }

    /// Set when follow-up runs may start after an arrival, in tests.
    pub fn set_follow_up_delays(&self, delays: Vec<Duration>) {
        *self.shared.follow_up_delays.lock_or_recover() = delays;
    }

    /// Whether job `job_id` has a run queued or running.
    fn is_busy(&self, job_id: i64) -> bool {
        self.shared
            .active
            .lock_or_recover()
            .values()
            .any(|e| e.job_id == job_id)
    }

    fn start_arrival_run(&self, job_id: i64) {
        match self.run_now(job_id, "email") {
            Ok(run_id) => log::info!("jobs: something arrived for job {job_id} (run {run_id})"),
            Err(e) => log::warn!("jobs: job {job_id} did not start on an arrival: {e}"),
        }
    }

    /// Something arrived for job `job_id` (a request in the inbox its watcher
    /// saw): run it now, or after the run it has.
    ///
    /// An arrival is only a hint, and one run can miss what it hints at: a
    /// request whose copy reaches Sent after it reaches the Inbox, and an
    /// arrival while the job was already running, whose scan may have been too
    /// early to see it. So follow-up runs may start at each of the follow-up
    /// delays: one does when an arrival came while the job was busy, or a
    /// request still waits for its Sent copy; when neither holds, the
    /// follow-ups end. A newer arrival replaces the ones before it.
    ///
    /// The Rust side of `onEmailWatchHit` in
    /// `src/lib/agent/jobs/types/email-research/watch.svelte.ts`.
    pub fn request_arrived(&self, job_id: i64) {
        let mine = Arc::new(FollowUps::default());
        if let Some(earlier) = self
            .shared
            .arrivals
            .lock_or_recover()
            .insert(job_id, mine.clone())
        {
            earlier.cancel.cancel();
        }
        if self.is_busy(job_id) {
            mine.again.store(true, Ordering::SeqCst);
        } else {
            self.start_arrival_run(job_id);
        }

        let runner = self.clone();
        let delays = self.shared.follow_up_delays.lock_or_recover().clone();
        tokio::spawn(async move {
            let started = tokio::time::Instant::now();
            for delay in delays {
                tokio::select! {
                    _ = mine.cancel.cancelled() => return,
                    _ = tokio::time::sleep_until(started + delay) => {}
                }
                if !runner.follow_up(job_id, &mine) {
                    break;
                }
            }
            // Done, unless a newer arrival took this job's place meanwhile.
            let mut arrivals = runner.shared.arrivals.lock_or_recover();
            if arrivals.get(&job_id).is_some_and(|f| Arc::ptr_eq(f, &mine)) {
                arrivals.remove(&job_id);
            }
        });
    }

    /// One follow-up of an arrival. `false` when there is nothing left to
    /// follow up.
    fn follow_up(&self, job_id: i64, mine: &FollowUps) -> bool {
        // Still going: the next follow-up looks again.
        if self.is_busy(job_id) {
            mine.again.store(true, Ordering::SeqCst);
            return true;
        }
        let waiting = self
            .shared
            .core
            .db
            .email_requests_open(job_id)
            .is_ok_and(|rows| rows.iter().any(|r| r.state == "waiting_sent"));
        if mine.again.swap(false, Ordering::SeqCst) || waiting {
            self.start_arrival_run(job_id);
            true
        } else {
            false
        }
    }

    /// Run one run at a time, whatever the settings say.
    pub fn set_serialize_all(&self, enabled: bool) {
        self.shared.serialize_all.store(enabled, Ordering::SeqCst);
    }

    pub fn serialize_all(&self) -> bool {
        self.shared.serialize_all.load(Ordering::SeqCst)
    }

    /// Let this runner run the unported pipelines too. For tests of the ports
    /// in progress only: the app never sets it.
    pub fn set_allow_unported(&self, allowed: bool) {
        self.shared.allow_unported.store(allowed, Ordering::SeqCst);
    }

    /// Point every run at `descriptor` instead of the job's model, in tests.
    pub fn set_test_descriptor(&self, descriptor: Option<BackendDescriptor>) {
        *self.shared.test_descriptor.lock_or_recover() = descriptor;
    }

    /// Whether this runner runs jobs of `job_type`.
    pub fn runs_job_type(&self, job_type: &str) -> bool {
        is_rust_owned_job_type(job_type)
            || (self.shared.allow_unported.load(Ordering::SeqCst)
                && UNPORTED_JOB_TYPES.contains(&job_type))
    }

    /// Whether this runner runs job `job_id`; false for one that is gone.
    pub fn owns_job(&self, job_id: i64) -> bool {
        self.shared
            .core
            .db
            .get_job(job_id)
            .is_ok_and(|job| self.runs_job_type(&job.job_type))
    }

    /// The runs queued or running now, oldest first.
    pub fn list_active(&self) -> Vec<ActiveJobRun> {
        let guard = self.shared.active.lock_or_recover();
        let mut out: Vec<ActiveJobRun> = guard
            .values()
            .map(|e| ActiveJobRun {
                job_id: e.job_id,
                run_id: e.run_id,
                job_type: e.job_type.clone(),
                status: if e.running { "running" } else { "queued" }.into(),
                trigger: e.trigger.clone(),
                started_at: e.started_at,
            })
            .collect();
        out.sort_by_key(|r| r.run_id);
        out
    }

    /// Cancel a queued or running run. `false` when this runner has no such run.
    pub fn cancel_run(&self, run_id: i64) -> bool {
        let guard = self.shared.active.lock_or_recover();
        match guard.get(&run_id) {
            Some(entry) => {
                entry.cancel.cancel();
                true
            }
            None => false,
        }
    }

    /// Queue a run nobody is there to answer for.
    pub fn run_now(&self, job_id: i64, trigger: &str) -> Result<i64, String> {
        self.run_now_with_delegate(job_id, trigger, Arc::new(HeadlessInteractionDelegate))
    }

    /// Queue a run of job `job_id`, with the delegate its turns ask through.
    /// Returns the run's id; `Err` when the job can't run here or as it stands.
    pub fn run_now_with_delegate(
        &self,
        job_id: i64,
        trigger: &str,
        interaction: Arc<dyn InteractionDelegate>,
    ) -> Result<i64, String> {
        let db = &self.shared.core.db;
        let job = db.get_job(job_id)?;
        if !self.runs_job_type(&job.job_type) {
            return Err(format!(
                "{} jobs run in the Haruspex window, not in the background.",
                job.job_type
            ));
        }
        if is_paused_by_lean(db, &job.job_type) {
            return Err("Lean mode pauses this job type.".into());
        }
        let step_prompts = plan_step_prompts(&job)?;
        let run_id = db.create_job_run(job_id, trigger, &step_prompts)?;

        let cancel = CancellationToken::new();
        self.shared.active.lock_or_recover().insert(
            run_id,
            ActiveEntry {
                job_id,
                run_id,
                job_type: job.job_type.clone(),
                trigger: trigger.to_string(),
                working_dir: Some(job.working_dir.trim().to_string()).filter(|d| !d.is_empty()),
                started_at: now_ms(),
                cancel: cancel.clone(),
                running: false,
                priority: trigger_priority(trigger),
                holds_awake: holds_awake(&ui_settings(db), &job.job_type),
            },
        );
        self.shared.core.events.publish(CoreEvent::JobProgress {
            job_id,
            run_id,
            status: "queued".into(),
            detail: None,
            checklist: None,
        });

        let shared = self.shared.clone();
        tokio::spawn(async move {
            shared.sync_keep_awake().await;
            shared.execute(job, run_id, interaction, cancel).await;
        });
        Ok(run_id)
    }
}

/// `result` with what saving it to a notebook did, when its job asks for
/// that (`jobs::notebook_output`): the notebook and the line the window shows,
/// or why it failed. Saving never fails the run.
fn with_notebook_save(
    core: &HaruspexCore,
    job: &JobWithSteps,
    run_id: i64,
    result: Value,
) -> Value {
    use crate::jobs::notebook_output::{save_run_results, SAVED_KEY};
    let saved = match save_run_results(&core.db, &core.events, job, run_id, &result, now_ms()) {
        Ok(None) => return result,
        Ok(Some(saved)) => json!({ "notebookId": saved.notebook_id, "message": saved.message }),
        Err(e) => {
            log::warn!("jobs: run {run_id}'s results were not saved to a notebook: {e}");
            json!({ "error": format!("Saving {}'s results to a notebook failed: {e}", job.name) })
        }
    };
    let mut result = result;
    if let Value::Object(map) = &mut result {
        map.insert(SAVED_KEY.into(), saved);
    }
    result
}

/// The model a job's turns run on: the job's own when it names one, else
/// Settings → Inference.
fn resolve_job_descriptor(job: &JobWithSteps, core: &HaruspexCore) -> BackendDescriptor {
    resolve_columns_descriptor(&crate::jobs::chain_model::ModelColumns::of(job), core)
}

/// The model a set of model columns names: their server when they name one,
/// else Settings → Inference. What they leave blank comes from Settings, as
/// the window's runner (`jobBackend.ts`) resolves it. A job's own columns, or
/// a stage's override (`TurnSpec::model`).
pub(crate) fn resolve_columns_descriptor(
    cols: &crate::jobs::chain_model::ModelColumns,
    core: &HaruspexCore,
) -> BackendDescriptor {
    let own_model = cols
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty());
    let Some(base_url) = own_model else {
        return crate::inference::resolve_descriptor_from_db(&core.db, core.secrets.as_ref());
    };
    let own = BackendOverride {
        base_url: base_url.to_string(),
        api_key: cols.api_key.clone(),
        api_key_id: cols.api_key_id.clone(),
        model_id: cols.model_id.clone(),
        context_size: cols.context_size.map(|n| n as u32),
        vision_supported: cols.vision_supported,
        discovered: None,
    };
    crate::inference::resolve_override_from_db(&core.db, core.secrets.as_ref(), Some(&own))
}

/// Whether run `me` may start now, beside the runs already there. It waits
/// behind a queued run of higher priority, and, when runs go one at a time,
/// behind every running run and every earlier run of its own priority.
/// Side by side, it waits for a running run of the same job or the same
/// working folder.
fn can_start_now(
    active: &HashMap<i64, ActiveEntry>,
    me: &ActiveEntry,
    one_at_a_time: bool,
) -> bool {
    active.values().filter(|e| e.run_id != me.run_id).all(|e| {
        if !e.running {
            let ahead = e.priority < me.priority
                || (one_at_a_time && e.priority == me.priority && e.run_id < me.run_id);
            return !ahead;
        }
        if one_at_a_time || e.job_id == me.job_id {
            return false;
        }
        match (&me.working_dir, &e.working_dir) {
            (Some(mine), Some(theirs)) => mine != theirs,
            _ => true,
        }
    })
}

impl Shared {
    /// Whether runs go one at a time now: the test switch, Jobs → One run at a
    /// time, lean mode, or a model too small to share.
    fn one_at_a_time(&self, descriptor: &BackendDescriptor) -> bool {
        if self.serialize_all.load(Ordering::SeqCst)
            || descriptor.capability_tier == ModelCapabilityTier::SmallLean
        {
            return true;
        }
        let ui = ui_settings(&self.core.db);
        let on = |key: &str| ui.get(key).and_then(Value::as_bool).unwrap_or(false);
        on("jobsOneAtATime") || on("leanMode")
    }

    /// Hold the computer awake while a run that asks for it is queued or
    /// running, and let go when none is.
    async fn sync_keep_awake(&self) {
        let wanted = self
            .active
            .lock_or_recover()
            .values()
            .any(|e| e.holds_awake);
        let changed = if wanted {
            self.core.keep_awake.acquire().await
        } else {
            self.core.keep_awake.release().await
        };
        if let Err(e) = changed {
            log::warn!("jobs: keep-awake not updated: {e}");
        }
    }

    /// Wait until run `run_id` may start, and mark it running. `false` when
    /// it was cancelled first.
    async fn wait_for_turn(
        &self,
        run_id: i64,
        descriptor: &BackendDescriptor,
        cancel: &CancellationToken,
    ) -> bool {
        loop {
            // Registered before the check, so a change between the check and
            // the wait is not missed.
            let changed = self.queue_changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();

            if cancel.is_cancelled() {
                return false;
            }
            let one_at_a_time = self.one_at_a_time(descriptor);
            {
                let mut active = self.active.lock_or_recover();
                let may_start = active
                    .get(&run_id)
                    .is_some_and(|me| can_start_now(&active, me, one_at_a_time));
                if may_start {
                    if let Some(me) = active.get_mut(&run_id) {
                        me.running = true;
                        me.started_at = now_ms();
                    }
                    drop(active);
                    // A run behind this one in priority may start beside it.
                    self.queue_changed.notify_waiters();
                    return true;
                }
            }
            tokio::select! {
                _ = cancel.cancelled() => return false,
                _ = &mut changed => {}
            }
        }
    }

    async fn execute(
        self: Arc<Self>,
        job: JobWithSteps,
        run_id: i64,
        interaction: Arc<dyn InteractionDelegate>,
        cancel: CancellationToken,
    ) {
        let core = &self.core;
        let descriptor = self
            .test_descriptor
            .lock_or_recover()
            .clone()
            .unwrap_or_else(|| resolve_job_descriptor(&job, core));

        if !self.wait_for_turn(run_id, &descriptor, &cancel).await {
            self.finish(job.id, run_id, "cancelled", Some("Cancelled while queued"))
                .await;
            return;
        }

        let started_at = now_ms();
        log_db_error("run start", core.db.mark_run_started(run_id, started_at));
        log_db_error(
            "run environment",
            core.db.set_run_environment(
                run_id,
                Some(&descriptor.model_id),
                Some(descriptor.reasoning_supported),
                None,
                Some(descriptor.context_size as i64),
            ),
        );
        core.events.publish(CoreEvent::JobProgress {
            job_id: job.id,
            run_id,
            status: "running".into(),
            detail: None,
            checklist: None,
        });

        let ctx = PipelineContext::new(
            core.clone(),
            job.clone(),
            run_id,
            descriptor,
            interaction,
            self.write_guard.clone(),
            cancel.clone(),
        )
        .with_runner(JobRunner {
            shared: self.clone(),
        });
        match dispatch_pipeline(&ctx).await {
            Ok(outcome) => {
                if let Some(result) = &outcome.result {
                    let stored = with_notebook_save(core, &job, run_id, result.clone());
                    log_db_error(
                        "run result",
                        core.db.set_run_result(run_id, &stored.to_string()),
                    );
                }
                if !ctx.steps_marked() {
                    // A pipeline that left its steps alone ran as one step.
                    ctx.start_step(0, &job.name);
                    ctx.finish_step(
                        0,
                        outcome.fallback_step_output.as_deref().unwrap_or(""),
                        None,
                    );
                }
                self.finish(job.id, run_id, "succeeded", None).await;
            }
            Err(err) => {
                let status = if cancel.is_cancelled() {
                    "cancelled"
                } else {
                    "failed"
                };
                let scrubbed = core.redactor.redact(&err);
                if !ctx.steps_marked() {
                    ctx.start_step(0, &job.name);
                }
                let done_so_far = ctx
                    .take_failure_output()
                    .map(|output| core.redactor.redact(&output));
                ctx.close_step(
                    ctx.live_step(),
                    status,
                    done_so_far.as_deref(),
                    Some(&scrubbed),
                    None,
                );
                self.finish(job.id, run_id, status, Some(&scrubbed)).await;
            }
        }
    }

    async fn finish(&self, job_id: i64, run_id: i64, status: &str, error: Option<&str>) {
        log_db_error(
            "run end",
            self.core
                .db
                .mark_run_finished(run_id, status, now_ms(), error),
        );
        self.active.lock_or_recover().remove(&run_id);
        self.queue_changed.notify_waiters();
        self.sync_keep_awake().await;
        self.core.events.publish(CoreEvent::JobProgress {
            job_id,
            run_id,
            status: status.to_string(),
            detail: error.map(String::from),
            checklist: None,
        });
    }
}

/// A run's bookkeeping write that failed must not stop the run, but it must
/// not vanish either.
fn log_db_error(what: &str, result: Result<(), String>) {
    if let Err(e) = result {
        log::warn!("jobs: {what} not saved: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(
        run_id: i64,
        job_id: i64,
        dir: Option<&str>,
        running: bool,
        priority: u8,
    ) -> ActiveEntry {
        ActiveEntry {
            job_id,
            run_id,
            job_type: "research".into(),
            trigger: "manual".into(),
            working_dir: dir.map(String::from),
            started_at: 0,
            cancel: CancellationToken::new(),
            running,
            priority,
            holds_awake: true,
        }
    }

    fn active(entries: Vec<ActiveEntry>) -> HashMap<i64, ActiveEntry> {
        entries.into_iter().map(|e| (e.run_id, e)).collect()
    }

    #[test]
    fn a_run_waits_for_its_own_job_and_its_own_folder() {
        let runs = active(vec![
            entry(1, 10, Some("/repo"), true, 0),
            entry(2, 10, None, false, 0),
            entry(3, 11, Some("/repo"), false, 0),
            entry(4, 12, Some("/other"), false, 0),
        ]);
        assert!(!can_start_now(&runs, &runs[&2], false), "same job");
        assert!(!can_start_now(&runs, &runs[&3], false), "same folder");
        assert!(can_start_now(&runs, &runs[&4], false));
    }

    #[test]
    fn one_at_a_time_runs_in_priority_then_queue_order() {
        let runs = active(vec![
            entry(1, 10, None, false, 3),
            entry(2, 11, None, false, 0),
            entry(3, 12, None, false, 0),
        ]);
        assert!(can_start_now(&runs, &runs[&2], true));
        assert!(!can_start_now(&runs, &runs[&3], true), "run 2 is ahead");
        assert!(!can_start_now(&runs, &runs[&1], true), "lower priority");

        let busy = active(vec![
            entry(1, 10, None, true, 3),
            entry(2, 11, None, false, 0),
        ]);
        assert!(!can_start_now(&busy, &busy[&2], true));
        assert!(can_start_now(&busy, &busy[&2], false));
    }

    #[test]
    fn a_queued_run_of_higher_priority_goes_first_even_side_by_side() {
        let runs = active(vec![
            entry(1, 10, None, false, 0),
            entry(2, 11, None, false, 3),
        ]);
        assert!(!can_start_now(&runs, &runs[&2], false));
        assert!(can_start_now(&runs, &runs[&1], false));
    }

    #[test]
    fn keep_awake_follows_the_setting() {
        assert!(holds_awake(&Value::Null, "research"));
        assert!(!holds_awake(&Value::Null, "news_digest"));
        assert!(holds_awake(
            &json!({ "jobKeepAwake": "all" }),
            "news_digest"
        ));
        assert!(!holds_awake(
            &json!({ "jobKeepAwake": "never" }),
            "research"
        ));
    }
}
