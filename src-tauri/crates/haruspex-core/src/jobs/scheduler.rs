//! The job scheduler inside `haruspex-core`: every 30 seconds it hands the
//! due jobs to [`JobRunner`].
//!
//! The window shows the next due time and the lean-mode pause with its own
//! copies, `computeNextDueAt` in `src/lib/stores/jobs.svelte.ts` and
//! `pausedByLean` in `src/lib/agent/jobs/types/lean.ts`; keep them in step.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone};
use serde_json::Value;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::core::HaruspexCore;
use crate::db::{InstanceDb, JobSummary, UserDb};
use crate::jobs::pipelines::github_requests::watch::GitHubWatch;
use crate::jobs::runner::JobRunner;
use crate::scope::UserScope;
use crate::settings::{get_section_value, SettingsSection};
use crate::time_util::now_ms;
use crate::tools::HeadlessInteractionDelegate;

const TICK_INTERVAL: Duration = Duration::from_secs(30);
const HOUR_MS: i64 = 3_600_000;

/// Lean mode's job types (Settings → General → Lean mode): research, and
/// backups, which run no model.
const LEAN_JOB_TYPES: &[&str] = &["research", "backup"];

fn ui_flag(db: &InstanceDb, key: &str, default: bool) -> bool {
    get_section_value(db, SettingsSection::Ui)
        .ok()
        .flatten()
        .and_then(|ui| ui.get(key).and_then(Value::as_bool))
        .unwrap_or(default)
}

/// Whether lean mode pauses jobs of `job_type` right now. They can't be run,
/// and a scheduled run is skipped.
pub fn is_paused_by_lean(db: &InstanceDb, job_type: &str) -> bool {
    !LEAN_JOB_TYPES.contains(&job_type) && ui_flag(db, "leanMode", false)
}

/// Whether a Home card says its job is one the user gave it (Add card → Use
/// a job) rather than one the card made.
fn card_uses_existing_job(card_config: &str) -> bool {
    serde_json::from_str::<Value>(card_config)
        .ok()
        .and_then(|config| config.get("existingJob").and_then(Value::as_bool))
        .unwrap_or(false)
}

/// Whether the job belongs to a Home card (Important emails, News) while
/// Settings → General → Home tab is off. Nobody would see its result, so its
/// scheduled run is skipped; Run now still runs it. A pinned job, or one a
/// card was given, is the user's own and keeps its schedule. Research by
/// email and GitHub requests always run: their answers go out by email or to
/// GitHub, so nobody needs the card to see them.
pub fn is_paused_with_home(db: &InstanceDb, user: &UserDb, job: &JobSummary) -> bool {
    let home_tab = crate::settings::personal::value_for(db, user, "homeTab")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    if home_tab || matches!(job.job_type.as_str(), "email_research" | "github_requests") {
        return false;
    }
    match user.list_home_cards() {
        Ok(cards) => cards.iter().any(|card| {
            card.job_id == Some(job.id)
                && card.card_type != "pinned_job"
                && !card_uses_existing_job(&card.config)
        }),
        Err(e) => {
            log::warn!(
                "jobs::scheduler: home cards not read, job {} runs: {e}",
                job.id
            );
            false
        }
    }
}

/// `"HH:MM"` as hours and minutes.
fn parse_time(time: &str) -> Option<(u32, u32)> {
    let (h, m) = time.split_once(':')?;
    let (h, m) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

/// `date` at `h:m` in `tz`. A time a clock change skips reads as the hour
/// after; a time it repeats reads as the first.
fn local_at<Tz: TimeZone>(tz: &Tz, date: NaiveDate, h: u32, m: u32) -> Option<DateTime<Tz>> {
    let naive = date.and_hms_opt(h, m, 0)?;
    tz.from_local_datetime(&naive).earliest().or_else(|| {
        tz.from_local_datetime(&(naive + chrono::Duration::hours(1)))
            .earliest()
    })
}

fn next_daily<Tz: TimeZone>(time: &str, now: &DateTime<Tz>) -> Option<i64> {
    let (h, m) = parse_time(time)?;
    let tz = now.timezone();
    let today = now.date_naive();
    let target = local_at(&tz, today, h, m)?;
    let target = if target <= *now {
        local_at(&tz, today.succ_opt()?, h, m)?
    } else {
        target
    };
    Some(target.timestamp_millis())
}

fn weekday_index(day: &str) -> Option<u32> {
    ["sun", "mon", "tue", "wed", "thu", "fri", "sat"]
        .iter()
        .position(|d| *d == day)
        .map(|i| i as u32)
}

fn next_weekly<Tz: TimeZone>(day: &str, time: &str, now: &DateTime<Tz>) -> Option<i64> {
    let (h, m) = parse_time(time)?;
    let tz = now.timezone();
    let today = now.date_naive();
    let days_ahead = (weekday_index(day)? + 7 - now.weekday().num_days_from_sunday()) % 7;
    let mut date = today + chrono::Duration::days(i64::from(days_ahead));
    if days_ahead == 0 && local_at(&tz, date, h, m)? <= *now {
        date += chrono::Duration::days(7);
    }
    Some(local_at(&tz, date, h, m)?.timestamp_millis())
}

/// When a job is next due, as epoch ms, read in `now`'s time zone.
///
/// `prev_due_ms` is the job's previous due time, used only by an `interval`
/// schedule so its cadence stays steady when a run took longer than the
/// interval. `None` for a manual job, and for a schedule whose stored
/// config can't be read.
pub fn next_due_at<Tz: TimeZone>(
    schedule_kind: &str,
    schedule_config: Option<&str>,
    prev_due_ms: Option<i64>,
    now: &DateTime<Tz>,
) -> Option<i64> {
    let config: Value = schedule_config
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let text = |key: &str| config.get(key).and_then(Value::as_str);
    let now_ms = now.timestamp_millis();
    match schedule_kind {
        // The next top of the hour, in UTC.
        "hourly" => Some(now_ms.div_euclid(HOUR_MS) * HOUR_MS + HOUR_MS),
        "daily" => next_daily(text("time")?, now),
        "weekly" => next_weekly(text("day")?, text("time")?, now),
        "interval" => {
            let minutes = config.get("minutes").and_then(Value::as_f64)?;
            let step_ms = (minutes * 60_000.0) as i64;
            if step_ms <= 0 {
                return None;
            }
            match prev_due_ms.filter(|prev| *prev > 0) {
                Some(prev) => {
                    // Anchored on the previous due time. Several intervals
                    // behind (the app was closed), skip ahead rather than
                    // fire a burst of catch-up runs.
                    let mut next = prev + step_ms;
                    if next <= now_ms {
                        next += ((now_ms - next) / step_ms + 1) * step_ms;
                    }
                    Some(next)
                }
                None => Some(now_ms + step_ms),
            }
        }
        _ => None,
    }
}

/// [`next_due_at`] in the computer's own time zone.
pub fn compute_next_due_at(
    schedule_kind: &str,
    schedule_config: Option<&str>,
    prev_due_ms: Option<i64>,
    now_ms: i64,
) -> Option<i64> {
    let now = Local.timestamp_millis_opt(now_ms).single()?;
    next_due_at(schedule_kind, schedule_config, prev_due_ms, &now)
}

/// Hands due jobs to [`JobRunner`]: on a 30-second tick, and at once when
/// [`JobScheduler::sync`] says a schedule changed.
pub struct JobScheduler {
    core: Arc<HaruspexCore>,
    runner: Arc<JobRunner>,
    notify: Arc<Notify>,
    cancel: CancellationToken,
}

impl JobScheduler {
    pub fn new(core: Arc<HaruspexCore>, runner: Arc<JobRunner>) -> Self {
        let notify = runner.schedule_changed();
        Self {
            core,
            runner,
            notify,
            cancel: CancellationToken::new(),
        }
    }

    /// Look for due jobs now: a job's schedule was edited or switched on.
    pub fn sync(&self) {
        self.runner.sync_schedule();
    }

    pub fn stop(&self) {
        self.cancel.cancel();
    }

    /// One tick at `now_ms`, over every user's jobs. Returns how many runs
    /// it queued.
    pub fn tick_at(&self, now_ms: i64) -> usize {
        self.core
            .scopes
            .all()
            .iter()
            .map(|scope| self.tick_for(scope, now_ms))
            .sum()
    }

    /// One tick of `scope`'s jobs.
    fn tick_for(&self, scope: &UserScope, now_ms: i64) -> usize {
        let db = &self.core.db;
        let due = match scope.db.list_due_jobs(now_ms) {
            Ok(list) => list,
            Err(e) => {
                log::warn!("jobs::scheduler: due jobs not read: {e}");
                return 0;
            }
        };
        let mut queued = 0;
        for job in due {
            // A type this build doesn't know (a newer one, say).
            if !self.runner.runs_job_type(&job.job_type) {
                continue;
            }
            // The next due time first, so a slow start can't fire the job
            // again on the next tick.
            let next = compute_next_due_at(
                &job.schedule_kind,
                job.schedule_config.as_deref(),
                job.next_due_at,
                now_ms,
            );
            if next.is_none() {
                log::warn!(
                    "jobs::scheduler: job {} has a {} schedule that could not be read; it is now manual",
                    job.id,
                    job.schedule_kind
                );
            }
            if let Err(e) = scope.db.set_job_next_due_at(job.id, next) {
                // Leaving the old due time would run the job on every tick.
                log::warn!(
                    "jobs::scheduler: job {} not rescheduled, skipped: {e}",
                    job.id
                );
                continue;
            }
            if is_paused_by_lean(db, &job.job_type) || is_paused_with_home(db, &scope.db, &job) {
                log::info!("jobs::scheduler: job {} is paused, run skipped", job.id);
                continue;
            }
            match self.runner.run_now_with_delegate(
                scope,
                job.id,
                "scheduled",
                Arc::new(HeadlessInteractionDelegate),
            ) {
                Ok(_) => queued += 1,
                Err(e) => log::warn!("jobs::scheduler: job {} did not start: {e}", job.id),
            }
        }
        queued
    }

    /// Start ticking, on the current Tokio runtime, and GitHub requests'
    /// poll beside it.
    pub fn start(self: &Arc<Self>) {
        Arc::new(GitHubWatch::new(self.core.clone(), self.runner.clone()))
            .start(self.cancel.clone());
        let sched = self.clone();
        tokio::spawn(async move {
            loop {
                sched.tick_at(now_ms());
                tokio::select! {
                    _ = sched.cancel.cancelled() => break,
                    _ = sched.notify.notified() => {}
                    _ = tokio::time::sleep(TICK_INTERVAL) => {}
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    /// A zone two hours ahead of UTC, so a test sees local time differ from UTC.
    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<FixedOffset> {
        FixedOffset::east_opt(2 * 3600)
            .unwrap()
            .with_ymd_and_hms(y, mo, d, h, mi, 0)
            .unwrap()
    }

    #[test]
    fn hourly_is_the_next_top_of_the_hour() {
        let now = at(2026, 12, 3, 10, 20);
        let next = next_due_at("hourly", None, None, &now).unwrap();
        assert_eq!(next, at(2026, 12, 3, 11, 0).timestamp_millis());
    }

    #[test]
    fn daily_is_today_at_the_time_or_tomorrow_once_it_has_passed() {
        let config = Some(r#"{"time":"09:30"}"#);
        let before = at(2026, 12, 3, 8, 0);
        assert_eq!(
            next_due_at("daily", config, None, &before).unwrap(),
            at(2026, 12, 3, 9, 30).timestamp_millis()
        );
        let after = at(2026, 12, 3, 9, 30);
        assert_eq!(
            next_due_at("daily", config, None, &after).unwrap(),
            at(2026, 12, 4, 9, 30).timestamp_millis()
        );
    }

    #[test]
    fn weekly_is_the_next_such_weekday_at_the_time() {
        // 2026-12-03 is a Thursday.
        let now = at(2026, 12, 3, 12, 0);
        let config = |day: &str| format!(r#"{{"day":"{day}","time":"08:00"}}"#);
        assert_eq!(
            next_due_at("weekly", Some(&config("mon")), None, &now).unwrap(),
            at(2026, 12, 7, 8, 0).timestamp_millis()
        );
        // The same weekday, with the time already gone: a week on.
        assert_eq!(
            next_due_at("weekly", Some(&config("thu")), None, &now).unwrap(),
            at(2026, 12, 10, 8, 0).timestamp_millis()
        );
        assert_eq!(
            next_due_at(
                "weekly",
                Some(r#"{"day":"thu","time":"18:00"}"#),
                None,
                &now
            )
            .unwrap(),
            at(2026, 12, 3, 18, 0).timestamp_millis()
        );
    }

    #[test]
    fn interval_keeps_its_cadence_and_skips_missed_runs() {
        let config = Some(r#"{"minutes":15}"#);
        let step = 15 * 60_000;
        let now = at(2026, 12, 3, 10, 0);
        let now_ms = now.timestamp_millis();
        // First scheduling: from now.
        assert_eq!(
            next_due_at("interval", config, None, &now).unwrap(),
            now_ms + step
        );
        // On time: the previous due time plus the interval.
        let prev = now_ms - 60_000;
        assert_eq!(
            next_due_at("interval", config, Some(prev), &now).unwrap(),
            prev + step
        );
        // Hours behind: the first slot after now, still on the old cadence.
        let stale = now_ms - 10 * step - 60_000;
        let next = next_due_at("interval", config, Some(stale), &now).unwrap();
        assert!(next > now_ms && next <= now_ms + step);
        assert_eq!((next - stale) % step, 0);
    }

    #[test]
    fn a_manual_job_or_an_unreadable_schedule_has_no_due_time() {
        let now = at(2026, 12, 3, 10, 0);
        assert_eq!(next_due_at("manual", None, None, &now), None);
        assert_eq!(next_due_at("daily", None, None, &now), None);
        assert_eq!(
            next_due_at("daily", Some(r#"{"time":"25:00"}"#), None, &now),
            None
        );
        assert_eq!(
            next_due_at(
                "weekly",
                Some(r#"{"day":"someday","time":"08:00"}"#),
                None,
                &now
            ),
            None
        );
        assert_eq!(
            next_due_at("interval", Some(r#"{"minutes":0}"#), None, &now),
            None
        );
        assert_eq!(
            next_due_at("interval", Some(r#"{"everyMinutes":5}"#), None, &now),
            None
        );
    }

    #[test]
    fn a_card_given_a_job_does_not_own_it() {
        assert!(card_uses_existing_job(r#"{"existingJob":true}"#));
        assert!(!card_uses_existing_job(r#"{"existingJob":false}"#));
        assert!(!card_uses_existing_job("{}"));
        assert!(!card_uses_existing_job("not json"));
    }
}
