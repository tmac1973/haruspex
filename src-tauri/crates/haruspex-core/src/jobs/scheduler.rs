//! Background job scheduler inside `haruspex-core` for the 8 Rust-owned unattended job types.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::core::HaruspexCore;
use crate::db::Database;
use crate::jobs::pipelines::supports_unattended_schedule;
use crate::jobs::runner::JobRunner;
use crate::settings::{get_section_value, SettingsSection};
use crate::time_util::now_ms;
use crate::tools::HeadlessInteractionDelegate;

const TICK_INTERVAL: Duration = Duration::from_secs(30);

/// Returns true when Lean Mode is enabled and `job_type` is paused (Lean Mode
/// keeps only `research` scheduled jobs active, matching TS `pausedByLean`).
pub fn is_paused_by_lean(db: &Database, job_type: &str) -> bool {
    if job_type == "research" {
        return false;
    }
    get_section_value(db, SettingsSection::Inference)
        .ok()
        .flatten()
        .and_then(|v| v.get("leanMode").and_then(Value::as_bool))
        .unwrap_or(false)
}

/// Returns true when the Home tab is disabled and `job_type` is a Home-card
/// digest job (matching TS `pausedWithHome`).
pub fn is_paused_with_home(db: &Database, job_type: &str) -> bool {
    if !matches!(job_type, "news_digest" | "email_digest" | "camera_digest") {
        return false;
    }
    let home_enabled = get_section_value(db, SettingsSection::Ui)
        .ok()
        .flatten()
        .and_then(|v| v.get("homeEnabled").and_then(Value::as_bool))
        .unwrap_or(true);
    !home_enabled
}

/// Compute the next due timestamp (epoch ms) for a scheduled job, stepping past `now_ms`.
pub fn compute_next_due_at(
    schedule_kind: &str,
    schedule_config: Option<&str>,
    prev_due_ms: Option<i64>,
    now_ms: i64,
) -> Option<i64> {
    let cfg: Value = schedule_config
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    match schedule_kind {
        "interval" => {
            let minutes = cfg
                .get("everyMinutes")
                .or_else(|| cfg.get("minutes"))
                .and_then(|v| v.as_i64())
                .or_else(|| {
                    cfg.get("everyHours")
                        .or_else(|| cfg.get("hours"))
                        .and_then(|v| v.as_i64())
                        .map(|h| h * 60)
                })?;
            if minutes <= 0 {
                return None;
            }
            let step_ms = minutes * 60 * 1000;
            let mut next = prev_due_ms.unwrap_or(now_ms) + step_ms;
            if next <= now_ms {
                let behind = now_ms - next;
                let jumps = (behind / step_ms) + 1;
                next += jumps * step_ms;
            }
            Some(next)
        }
        "daily" => {
            let day_ms = 24 * 60 * 60 * 1000i64;
            let mut next = prev_due_ms.unwrap_or(now_ms) + day_ms;
            while next <= now_ms {
                next += day_ms;
            }
            Some(next)
        }
        _ => None,
    }
}

/// Polls SQLite for due Rust-owned jobs every 30s (or immediately when [`JobScheduler::sync`]
/// is called after a schedule edit) and dispatches them to [`JobRunner`].
pub struct JobScheduler {
    core: Arc<HaruspexCore>,
    runner: Arc<JobRunner>,
    notify: Arc<Notify>,
    cancel: CancellationToken,
}

impl JobScheduler {
    pub fn new(core: Arc<HaruspexCore>, runner: Arc<JobRunner>) -> Self {
        Self {
            core,
            runner,
            notify: Arc::new(Notify::new()),
            cancel: CancellationToken::new(),
        }
    }

    /// Wake the scheduler loop immediately after a job schedule is edited or toggled.
    pub fn sync(&self) {
        self.notify.notify_one();
    }

    pub fn stop(&self) {
        self.cancel.cancel();
    }

    /// Run one scheduler tick at `now_ms`, returning the number of jobs enqueued.
    pub fn tick_at(&self, now_ms: i64) -> usize {
        let due = match self.core.db.list_due_jobs(now_ms) {
            Ok(list) => list,
            Err(e) => {
                log::warn!("jobs::scheduler: list_due_jobs failed: {e}");
                return 0;
            }
        };
        let mut enqueued = 0usize;
        for job in due {
            // Scheduled runs always use HeadlessInteractionDelegate and skip interactive-only types.
            if !supports_unattended_schedule(&job.job_type) {
                continue;
            }
            let next = compute_next_due_at(
                &job.schedule_kind,
                job.schedule_config.as_deref(),
                job.next_due_at,
                now_ms,
            );
            let _ = self.core.db.set_job_next_due_at(job.id, next);
            if is_paused_by_lean(&self.core.db, &job.job_type)
                || is_paused_with_home(&self.core.db, &job.job_type)
            {
                continue;
            }
            if self
                .runner
                .run_now_with_delegate(job.id, "scheduled", Arc::new(HeadlessInteractionDelegate))
                .is_ok()
            {
                enqueued += 1;
            }
        }
        enqueued
    }

    /// Start the background 30s ticker task on the current Tokio runtime.
    pub fn start(self: &Arc<Self>) {
        let sched = self.clone();
        tokio::spawn(async move {
            loop {
                sched.tick_at(now_ms());
                tokio::select! {
                    _ = sched.cancel.cancelled() => break,
                    _ = sched.notify.notified() => continue,
                    _ = tokio::time::sleep(TICK_INTERVAL) => continue,
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_interval_next_due_stepping_past_now() {
        let next = compute_next_due_at(
            "interval",
            Some(r#"{"everyMinutes": 15}"#),
            Some(1_000_000),
            10_000_000,
        )
        .unwrap();
        assert!(next > 10_000_000);
        assert_eq!((next - 1_000_000) % (15 * 60 * 1000), 0);
    }
}
