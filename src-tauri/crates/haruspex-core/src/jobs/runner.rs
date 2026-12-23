//! The job runner inside `haruspex-core`: a run's lifecycle, its rows in the
//! database, the queue (one run of a job at a time, one run per working
//! folder, one run that may ask its user things, and one run in all under One
//! run at a time or lean mode), the
//! keep-awake hold, cancellation, and `CoreEvent::JobProgress`.
//!
//! It runs the types in `RUST_OWNED_JOB_TYPES` and refuses any other.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::FutureExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::core::{panic_text, HaruspexCore};
use crate::db::{InstanceDb, JobWithSteps};
use crate::events::CoreEvent;
use crate::inference::{BackendDescriptor, BackendOverride, ModelCapabilityTier};
use crate::jobs::pipelines::{
    dispatch_pipeline, is_rust_owned_job_type, plan_step_prompts, PipelineContext,
};
use crate::jobs::scheduler::is_paused_by_lean;
use crate::scope::UserScope;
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

/// A run, by whose it is: each user's jobs and runs are numbered in their
/// own tables, so a run id alone names a run only within one user's.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct RunKey {
    user: Option<String>,
    run_id: i64,
}

impl RunKey {
    fn new(user: Option<&str>, run_id: i64) -> Self {
        Self {
            user: user.map(String::from),
            run_id,
        }
    }
}

/// A job, by whose it is: a user and their job id.
type JobKey = (Option<String>, i64);

struct ActiveEntry {
    /// Whose run it is.
    user: Option<String>,
    job_id: i64,
    run_id: i64,
    job_type: String,
    trigger: String,
    working_dir: Option<String>,
    started_at: i64,
    cancel: CancellationToken,
    running: bool,
    priority: u8,
    /// Whether this run may stop to ask its user something.
    asks_user: bool,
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
/// in their definition in `src/lib/agent/jobs/types/`): under Settings → General → Keep the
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

/// The job types that stop to ask the user things (`supportsSchedule: false`
/// in their definition in `src/lib/agent/jobs/types/`).
fn interviews_the_user(job_type: &str) -> bool {
    matches!(
        job_type,
        "guided_planning"
            | "autonomous_coding"
            | "asset_generation"
            | "model_generation"
            | "video_sequence"
    )
}

fn ui_settings(db: &InstanceDb) -> Value {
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
    active: Mutex<HashMap<RunKey, ActiveEntry>>,
    /// Woken whenever a run starts or leaves, for queued runs to look again.
    queue_changed: Notify,
    /// Woken when a job's schedule may have changed, for the scheduler to
    /// look for due jobs. Kept here so that whoever holds the runner (the
    /// HTTP API) can reach the scheduler built on it.
    schedule_changed: Arc<Notify>,
    serialize_all: AtomicBool,
    write_guard: Arc<crate::code::CodeWriteGuard>,
    /// A descriptor tests point every run at, in place of the job's model.
    test_descriptor: Mutex<Option<BackendDescriptor>>,
    /// Per user and job, the follow-up runs its last arrival still has to come.
    arrivals: Mutex<HashMap<JobKey, Arc<FollowUps>>>,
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

    /// Whether `scope`'s job `job_id` has a run queued or running.
    pub fn is_busy(&self, scope: &UserScope, job_id: i64) -> bool {
        self.shared
            .active
            .lock_or_recover()
            .values()
            .any(|e| e.job_id == job_id && e.user.as_deref() == scope.user_id())
    }

    fn start_arrival_run(&self, scope: &UserScope, job_id: i64) {
        match self.run_now(scope, job_id, "email") {
            Ok(run_id) => log::info!("jobs: something arrived for job {job_id} (run {run_id})"),
            Err(e) => log::warn!("jobs: job {job_id} did not start on an arrival: {e}"),
        }
    }

    /// Something arrived for `scope`'s job `job_id` (a request in the inbox its watcher
    /// saw): run it now, or after the run it has.
    ///
    /// An arrival is only a hint, and one run can miss what it hints at: a
    /// request whose copy reaches Sent after it reaches the Inbox, and an
    /// arrival while the job was already running, whose scan may have been too
    /// early to see it. So follow-up runs may start at each of the follow-up
    /// delays: one does when an arrival came while the job was busy, or a
    /// request still waits for its Sent copy; when neither holds, the
    /// follow-ups end. A newer arrival replaces the ones before it.
    pub fn request_arrived(&self, scope: &UserScope, job_id: i64) {
        let key = (scope.user_id().map(String::from), job_id);
        let mine = Arc::new(FollowUps::default());
        if let Some(earlier) = self
            .shared
            .arrivals
            .lock_or_recover()
            .insert(key.clone(), mine.clone())
        {
            earlier.cancel.cancel();
        }
        if self.is_busy(scope, job_id) {
            mine.again.store(true, Ordering::SeqCst);
        } else {
            self.start_arrival_run(scope, job_id);
        }

        let runner = self.clone();
        let scope = scope.clone();
        let delays = self.shared.follow_up_delays.lock_or_recover().clone();
        tokio::spawn(async move {
            let started = tokio::time::Instant::now();
            for delay in delays {
                tokio::select! {
                    _ = mine.cancel.cancelled() => return,
                    _ = tokio::time::sleep_until(started + delay) => {}
                }
                if !runner.follow_up(&scope, job_id, &mine) {
                    break;
                }
            }
            // Done, unless a newer arrival took this job's place meanwhile.
            let mut arrivals = runner.shared.arrivals.lock_or_recover();
            if arrivals.get(&key).is_some_and(|f| Arc::ptr_eq(f, &mine)) {
                arrivals.remove(&key);
            }
        });
    }

    /// One follow-up of an arrival. `false` when there is nothing left to
    /// follow up.
    fn follow_up(&self, scope: &UserScope, job_id: i64, mine: &FollowUps) -> bool {
        // Still going: the next follow-up looks again.
        if self.is_busy(scope, job_id) {
            mine.again.store(true, Ordering::SeqCst);
            return true;
        }
        let waiting = scope
            .db
            .email_requests_open(job_id)
            .is_ok_and(|rows| rows.iter().any(|r| r.state == "waiting_sent"));
        if mine.again.swap(false, Ordering::SeqCst) || waiting {
            self.start_arrival_run(scope, job_id);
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

    /// Point every run at `descriptor` instead of the job's model, in tests.
    pub fn set_test_descriptor(&self, descriptor: Option<BackendDescriptor>) {
        *self.shared.test_descriptor.lock_or_recover() = descriptor;
    }

    /// Whether this runner runs jobs of `job_type`.
    pub fn runs_job_type(&self, job_type: &str) -> bool {
        is_rust_owned_job_type(job_type)
    }

    /// Whether this runner runs `scope`'s job `job_id`; false for one that is
    /// gone.
    pub fn owns_job(&self, scope: &UserScope, job_id: i64) -> bool {
        scope
            .db
            .get_job(job_id)
            .is_ok_and(|job| self.runs_job_type(&job.job_type))
    }

    /// How many runs are queued and how many run now, every user's.
    pub fn active_counts(&self) -> (usize, usize) {
        let guard = self.shared.active.lock_or_recover();
        let running = guard.values().filter(|e| e.running).count();
        (guard.len() - running, running)
    }

    /// `user`'s runs queued or running now, oldest first.
    pub fn list_active(&self, user: Option<&str>) -> Vec<ActiveJobRun> {
        let guard = self.shared.active.lock_or_recover();
        let mut out: Vec<ActiveJobRun> = guard
            .values()
            .filter(|e| e.user.as_deref() == user)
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

    /// Cancel `user`'s queued or running run. `false` when this runner has no
    /// such run.
    pub fn cancel_run(&self, user: Option<&str>, run_id: i64) -> bool {
        let guard = self.shared.active.lock_or_recover();
        match guard.get(&RunKey::new(user, run_id)) {
            Some(entry) => {
                entry.cancel.cancel();
                true
            }
            None => false,
        }
    }

    /// Cancel every queued and running run of `user`, and the follow-ups of
    /// mail that arrived for them, when they are removed. Returns how many
    /// runs were cancelled.
    pub fn stop_user(&self, user: &str) -> usize {
        let cancelled = {
            let guard = self.shared.active.lock_or_recover();
            guard
                .values()
                .filter(|e| e.user.as_deref() == Some(user))
                .map(|e| e.cancel.cancel())
                .count()
        };
        self.shared
            .arrivals
            .lock_or_recover()
            .retain(|(owner, _), follow_ups| {
                let theirs = owner.as_deref() == Some(user);
                if theirs {
                    follow_ups.cancel.cancel();
                }
                !theirs
            });
        cancelled
    }

    /// Queue a run nobody is there to answer for.
    pub fn run_now(&self, scope: &UserScope, job_id: i64, trigger: &str) -> Result<i64, String> {
        self.run_now_with_delegate(
            scope,
            job_id,
            trigger,
            Arc::new(HeadlessInteractionDelegate),
        )
    }

    /// Queue a run of `scope`'s job `job_id`, with the delegate its turns ask
    /// through. Returns the run's id; `Err` when the job can't run here or as
    /// it stands.
    pub fn run_now_with_delegate(
        &self,
        scope: &UserScope,
        job_id: i64,
        trigger: &str,
        interaction: Arc<dyn InteractionDelegate>,
    ) -> Result<i64, String> {
        let db = &self.shared.core.db;
        let job = scope.db.get_job(job_id)?;
        if !self.runs_job_type(&job.job_type) {
            return Err(format!("Haruspex has no {} job type.", job.job_type));
        }
        if is_paused_by_lean(db, &job.job_type) {
            return Err("Lean mode pauses this job type.".into());
        }
        // A job saved before its user was held to their folders may name
        // another: it doesn't run there.
        let core = &self.shared.core;
        if let Some(roots) = core.roots_for(scope.user_id())? {
            if !job.working_dir.trim().is_empty() {
                crate::workspaces::check_folder(&job.working_dir, &core.data_dir, Some(&roots))?;
            }
        }
        let step_prompts = plan_step_prompts(&job)?;
        let run_id = scope.db.create_job_run(job_id, trigger, &step_prompts)?;

        let cancel = CancellationToken::new();
        let key = RunKey::new(scope.user_id(), run_id);
        self.shared.active.lock_or_recover().insert(
            key.clone(),
            ActiveEntry {
                user: key.user.clone(),
                job_id,
                run_id,
                job_type: job.job_type.clone(),
                trigger: trigger.to_string(),
                working_dir: Some(job.working_dir.trim().to_string()).filter(|d| !d.is_empty()),
                started_at: now_ms(),
                cancel: cancel.clone(),
                running: false,
                priority: trigger_priority(trigger),
                asks_user: interaction.can_ask() && interviews_the_user(&job.job_type),
                holds_awake: holds_awake(&ui_settings(db), &job.job_type),
            },
        );
        scope.events.publish(CoreEvent::JobProgress {
            job_id,
            run_id,
            status: "queued".into(),
            detail: None,
            checklist: None,
        });

        let shared = self.shared.clone();
        let scope = scope.clone();
        tokio::spawn(async move {
            shared.sync_keep_awake().await;
            // What the run writes is the run's, so its tools may tidy it.
            let db = shared.core.db.clone();
            crate::tools::created_files::in_run(
                db,
                run_id,
                shared.execute(scope, job, key, interaction, cancel),
            )
            .await;
        });
        Ok(run_id)
    }
}

/// Mark interrupted the runs a previous session left queued or running (a
/// hard close, a crash), in every user's tables: they can't go on. Done once,
/// before a runner takes any.
pub fn recover_orphan_runs(scopes: &crate::scope::UserScopes) {
    for scope in scopes.all() {
        match scope.db.recover_orphan_runs() {
            Ok(n) if n > 0 => log::info!("jobs: {n} unfinished run(s) marked interrupted"),
            Ok(_) => {}
            Err(e) => log::warn!("jobs: unfinished runs not recovered: {e}"),
        }
    }
}

/// `result` with what saving it to a notebook did, when its job asks for
/// that (`jobs::notebook_output`): the notebook and the line the window shows,
/// or why it failed. Saving never fails the run.
fn with_notebook_save(
    core: &HaruspexCore,
    scope: &UserScope,
    job: &JobWithSteps,
    run_id: i64,
    result: Value,
) -> Value {
    use crate::jobs::notebook_output::{save_run_results, SAVED_KEY};
    let saved = match save_run_results(
        &core.db,
        &scope.db,
        &scope.events,
        job,
        run_id,
        &result,
        now_ms(),
    ) {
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
/// else Settings → Inference. What they leave blank comes from Settings. A
/// job's own columns, or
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

/// How runs share the runner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Serial {
    /// Side by side.
    No,
    /// Each user's runs one at a time (Jobs → One run at a time): one
    /// person's runs never wait for another's.
    PerUser,
    /// Every run one at a time, whoever's: the machine can take no more
    /// (lean mode, a model too small to share, the test switch).
    All,
}

/// Whether runs `a` and `b` can't run side by side, whatever the settings: one
/// person's runs of one job, or two that may both ask them something, or two
/// in one working folder, whoever's they are.
fn clash(a: &ActiveEntry, b: &ActiveEntry) -> bool {
    let same_user = a.user == b.user;
    (same_user && (a.job_id == b.job_id || (a.asks_user && b.asks_user)))
        || (a.working_dir.is_some() && a.working_dir == b.working_dir)
}

/// Whether run `me` may start now, beside the runs already there.
///
/// It waits for a running run it can't run beside: one it clashes with, or any
/// at all when runs go one at a time. It also waits behind a queued run that
/// goes first: one of higher priority, or an earlier one of its own priority
/// that it can't run beside. A queued run that itself waits for a running one
/// doesn't hold `me` back, unless `me` would then be in its way too.
///
/// Priority and [`Serial::PerUser`] weigh only its owner's runs; a folder is
/// in use whoever uses it. Queued runs wait only for ones before them in
/// (priority, run id) order, so no two ever wait for each other.
fn can_start_now(active: &HashMap<RunKey, ActiveEntry>, me: &ActiveEntry, serial: Serial) -> bool {
    let weighs = |a: &ActiveEntry, b: &ActiveEntry| serial == Serial::All || a.user == b.user;
    let apart =
        |a: &ActiveEntry, b: &ActiveEntry| (serial != Serial::No && weighs(a, b)) || clash(a, b);
    let waits_for_a_running_run =
        |run: &ActiveEntry| active.values().any(|e| e.running && apart(run, e));
    let goes_first = |e: &ActiveEntry| {
        weighs(e, me)
            && (e.priority < me.priority
                || (e.priority == me.priority && e.run_id < me.run_id && apart(e, me)))
    };
    !waits_for_a_running_run(me)
        && !active
            .values()
            .any(|e| !e.running && goes_first(e) && (apart(e, me) || !waits_for_a_running_run(e)))
}

impl Shared {
    /// Whether runs go one at a time now: every run with the test switch,
    /// lean mode, or a model too small to share; each user's with Jobs → One
    /// run at a time.
    fn serial(&self, descriptor: &BackendDescriptor) -> Serial {
        let ui = ui_settings(&self.core.db);
        let on = |key: &str| ui.get(key).and_then(Value::as_bool).unwrap_or(false);
        if self.serialize_all.load(Ordering::SeqCst)
            || descriptor.capability_tier == ModelCapabilityTier::SmallLean
            || on("leanMode")
        {
            Serial::All
        } else if on("jobsOneAtATime") {
            Serial::PerUser
        } else {
            Serial::No
        }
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
        key: &RunKey,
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
            let serial = self.serial(descriptor);
            {
                let mut active = self.active.lock_or_recover();
                let may_start = active
                    .get(key)
                    .is_some_and(|me| can_start_now(&active, me, serial));
                if may_start {
                    if let Some(me) = active.get_mut(key) {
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
        scope: UserScope,
        job: JobWithSteps,
        key: RunKey,
        interaction: Arc<dyn InteractionDelegate>,
        cancel: CancellationToken,
    ) {
        let core = &self.core;
        let run_id = key.run_id;
        let descriptor = self
            .test_descriptor
            .lock_or_recover()
            .clone()
            .unwrap_or_else(|| resolve_job_descriptor(&job, core));

        if !self.wait_for_turn(&key, &descriptor, &cancel).await {
            self.finish(
                &scope,
                job.id,
                &key,
                "cancelled",
                Some("Cancelled while queued"),
            )
            .await;
            return;
        }

        let started_at = now_ms();
        log_db_error("run start", scope.db.mark_run_started(run_id, started_at));
        log_db_error(
            "run environment",
            scope.db.set_run_environment(
                run_id,
                Some(&descriptor.model_id),
                Some(descriptor.reasoning_supported),
                None,
                Some(descriptor.context_size as i64),
            ),
        );
        scope.events.publish(CoreEvent::JobProgress {
            job_id: job.id,
            run_id,
            status: "running".into(),
            detail: None,
            checklist: None,
        });

        let ctx = PipelineContext::new(
            core.clone(),
            scope.clone(),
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
        // A panic must still end the run: else it stays running for good, and
        // its job can't run again until a restart.
        let outcome = std::panic::AssertUnwindSafe(dispatch_pipeline(&ctx))
            .catch_unwind()
            .await
            .unwrap_or_else(|panic| {
                let what = panic_text(panic.as_ref());
                log::error!("jobs: run {run_id} panicked: {what}");
                Err(format!(
                    "Haruspex hit an internal error, so the run stopped ({what})."
                ))
            });
        match outcome {
            Ok(outcome) => {
                if let Some(result) = &outcome.result {
                    let stored = with_notebook_save(core, &scope, &job, run_id, result.clone());
                    log_db_error(
                        "run result",
                        scope.db.set_run_result(run_id, &stored.to_string()),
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
                self.finish(&scope, job.id, &key, "succeeded", None).await;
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
                self.finish(&scope, job.id, &key, status, Some(&scrubbed))
                    .await;
            }
        }
    }

    async fn finish(
        &self,
        scope: &UserScope,
        job_id: i64,
        key: &RunKey,
        status: &str,
        error: Option<&str>,
    ) {
        let run_id = key.run_id;
        log_db_error(
            "run end",
            scope.db.mark_run_finished(run_id, status, now_ms(), error),
        );
        self.active.lock_or_recover().remove(key);
        self.queue_changed.notify_waiters();
        self.sync_keep_awake().await;
        scope.events.publish(CoreEvent::JobProgress {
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
            user: None,
            job_id,
            run_id,
            job_type: "research".into(),
            trigger: "manual".into(),
            working_dir: dir.map(String::from),
            started_at: 0,
            cancel: CancellationToken::new(),
            running,
            priority,
            asks_user: false,
            holds_awake: true,
        }
    }

    fn active(entries: Vec<ActiveEntry>) -> HashMap<RunKey, ActiveEntry> {
        entries
            .into_iter()
            .map(|e| (RunKey::new(e.user.as_deref(), e.run_id), e))
            .collect()
    }

    fn at(runs: &HashMap<RunKey, ActiveEntry>, run_id: i64) -> &ActiveEntry {
        &runs[&RunKey::new(None, run_id)]
    }

    #[test]
    fn a_run_waits_for_its_own_job_and_its_own_folder() {
        let runs = active(vec![
            entry(1, 10, Some("/repo"), true, 0),
            entry(2, 10, None, false, 0),
            entry(3, 11, Some("/repo"), false, 0),
            entry(4, 12, Some("/other"), false, 0),
        ]);
        assert!(!can_start_now(&runs, at(&runs, 2), Serial::No), "same job");
        assert!(
            !can_start_now(&runs, at(&runs, 3), Serial::No),
            "same folder"
        );
        assert!(can_start_now(&runs, at(&runs, 4), Serial::No));
    }

    #[test]
    fn two_users_runs_of_the_same_ids_are_different_runs_but_share_a_folder() {
        let mut ann = entry(1, 10, Some("/repo"), true, 0);
        ann.user = Some("ann".into());
        let mut bob = entry(1, 10, None, false, 0);
        bob.user = Some("bob".into());
        let mut bob_in_repo = entry(2, 11, Some("/repo"), false, 0);
        bob_in_repo.user = Some("bob".into());
        let runs = active(vec![ann, bob, bob_in_repo]);
        let bobs = |run_id| &runs[&RunKey::new(Some("bob"), run_id)];
        assert_eq!(runs.len(), 3, "run 1 is Ann's and Bob's");
        assert!(
            can_start_now(&runs, bobs(1), Serial::No),
            "Bob's job 10 isn't Ann's"
        );
        assert!(
            !can_start_now(&runs, bobs(2), Serial::No),
            "the folder is the same"
        );
    }

    #[test]
    fn one_at_a_time_runs_in_priority_then_queue_order() {
        let runs = active(vec![
            entry(1, 10, None, false, 3),
            entry(2, 11, None, false, 0),
            entry(3, 12, None, false, 0),
        ]);
        assert!(can_start_now(&runs, at(&runs, 2), Serial::All));
        assert!(
            !can_start_now(&runs, at(&runs, 3), Serial::All),
            "run 2 is ahead"
        );
        assert!(
            !can_start_now(&runs, at(&runs, 1), Serial::All),
            "lower priority"
        );

        let busy = active(vec![
            entry(1, 10, None, true, 3),
            entry(2, 11, None, false, 0),
        ]);
        assert!(!can_start_now(&busy, at(&busy, 2), Serial::All));
        assert!(can_start_now(&busy, at(&busy, 2), Serial::No));
    }

    /// Jobs → One run at a time holds each person to one run, and never
    /// makes one person wait for another; lean mode holds everyone to one.
    #[test]
    fn one_at_a_time_is_each_users_unless_the_machine_needs_it() {
        let mut ann = entry(1, 10, None, true, 3);
        ann.user = Some("ann".into());
        let mut anns_next = entry(2, 11, None, false, 3);
        anns_next.user = Some("ann".into());
        let mut anns_manual = entry(3, 12, None, false, 0);
        anns_manual.user = Some("ann".into());
        let mut bob = entry(1, 20, None, false, 3);
        bob.user = Some("bob".into());
        let runs = active(vec![ann, anns_next, anns_manual, bob]);
        let of = |user: &str, run_id| &runs[&RunKey::new(Some(user), run_id)];
        assert!(can_start_now(&runs, of("bob", 1), Serial::PerUser));
        assert!(!can_start_now(&runs, of("ann", 2), Serial::PerUser));
        assert!(!can_start_now(&runs, of("bob", 1), Serial::All));
        // Ann's queued manual run ranks ahead of her own runs, not Bob's.
        assert!(can_start_now(&runs, of("bob", 1), Serial::No));
        assert!(!can_start_now(&runs, of("ann", 2), Serial::No));
    }

    #[test]
    fn a_queued_run_of_higher_priority_goes_first_even_side_by_side() {
        let runs = active(vec![
            entry(1, 10, None, false, 0),
            entry(2, 11, None, false, 3),
        ]);
        assert!(!can_start_now(&runs, at(&runs, 2), Serial::No));
        assert!(can_start_now(&runs, at(&runs, 1), Serial::No));
    }

    fn asking(mut run: ActiveEntry) -> ActiveEntry {
        run.asks_user = true;
        run
    }

    #[test]
    fn one_run_at_a_time_asks_a_person_things() {
        let mut bobs = asking(entry(1, 20, None, false, 0));
        bobs.user = Some("bob".into());
        let runs = active(vec![
            asking(entry(1, 10, Some("/a"), true, 0)),
            asking(entry(2, 11, Some("/b"), false, 0)),
            entry(3, 12, Some("/c"), false, 0),
            bobs,
        ]);
        assert!(!can_start_now(&runs, at(&runs, 2), Serial::No));
        assert!(can_start_now(&runs, at(&runs, 3), Serial::No));
        let bobs = &runs[&RunKey::new(Some("bob"), 1)];
        assert!(can_start_now(&runs, bobs, Serial::No), "asked elsewhere");
    }

    #[test]
    fn a_blocked_run_holds_back_only_runs_in_its_way() {
        // Runs 2 and 3 wait for run 1: its job, and another interview.
        let runs = active(vec![
            asking(entry(1, 10, None, true, 3)),
            entry(2, 10, Some("/repo"), false, 0),
            asking(entry(3, 11, None, false, 0)),
            entry(4, 12, None, false, 3),
            entry(5, 13, Some("/repo"), false, 3),
        ]);
        assert!(can_start_now(&runs, at(&runs, 4), Serial::No));
        assert!(
            !can_start_now(&runs, at(&runs, 5), Serial::No),
            "run 2 would wait for it next"
        );
    }

    #[test]
    fn runs_that_cannot_run_together_go_in_queue_order() {
        let runs = active(vec![
            asking(entry(1, 10, None, false, 0)),
            asking(entry(2, 11, None, false, 0)),
            entry(3, 12, None, false, 0),
        ]);
        assert!(can_start_now(&runs, at(&runs, 1), Serial::No));
        assert!(!can_start_now(&runs, at(&runs, 2), Serial::No));
        assert!(can_start_now(&runs, at(&runs, 3), Serial::No));
    }

    /// Whatever is queued, starting every run that may start and ending the
    /// oldest one running gets through them all, and never runs two together
    /// that can't be.
    #[test]
    fn every_queued_run_gets_its_turn() {
        const RUNS: usize = 4;
        // Each run is one of these: user, job, folder, asks, priority.
        let kinds = [
            (None, 1, None, true, 0),
            (None, 1, Some("/a"), false, 3),
            (None, 2, Some("/a"), true, 3),
            (None, 3, None, false, 0),
            (Some("bob"), 1, Some("/a"), true, 0),
            (Some("bob"), 2, None, true, 3),
        ];
        for serial in [Serial::No, Serial::PerUser, Serial::All] {
            for combination in 0..kinds.len().pow(RUNS as u32) {
                let mut runs = active(
                    (0..RUNS)
                        .map(|n| {
                            let pick = combination / kinds.len().pow(n as u32) % kinds.len();
                            let (user, job, dir, asks, priority) = kinds[pick];
                            let mut run = entry(n as i64, job, dir, false, priority);
                            run.user = user.map(String::from);
                            run.asks_user = asks;
                            run
                        })
                        .collect(),
                );
                while !runs.is_empty() {
                    while let Some(key) = runs
                        .iter()
                        .find(|(_, e)| !e.running && can_start_now(&runs, e, serial))
                        .map(|(key, _)| key.clone())
                    {
                        let me = &runs[&key];
                        assert!(!runs.values().any(|e| e.running && clash(e, me)));
                        runs.get_mut(&key).unwrap().running = true;
                    }
                    let oldest = runs
                        .iter()
                        .filter(|(_, e)| e.running)
                        .min_by_key(|(_, e)| e.run_id)
                        .map(|(key, _)| key.clone())
                        .unwrap_or_else(|| panic!("{serial:?} {combination}: all wait"));
                    runs.remove(&oldest);
                }
            }
        }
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
