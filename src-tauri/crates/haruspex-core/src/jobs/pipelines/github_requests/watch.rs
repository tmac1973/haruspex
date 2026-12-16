//! GitHub requests' poll: every [`POLL`] it looks at each GitHub requests
//! job and runs it, with the `github` trigger, when there may be something
//! to do. The job's schedule stays the backup check.
//!
//! A job is run only when it has an unfinished request (bar a fix whose
//! coding run is still going), a repo it has never checked, or a repo with
//! an open issue updated since the last check. That last costs one
//! `list_issues` call for one issue per repo, so a quiet repo costs one
//! request per poll and a quiet hour doesn't fill the run history.
//!
//! A job is skipped while it is archived, paused by lean mode, already
//! queued or running, or while its owner's GitHub isn't running. On a
//! server with users each job is looked at as its owner: their GitHub
//! server and their jobs ([`github::connect`] with the job's scope).
//!
//! GitHub's rate limit (a 403 or 429, or an error that names the limit)
//! backs a job off from [`BACKOFF_MIN`] to [`BACKOFF_MAX`].
//!
//! [`JobScheduler::start`](crate::jobs::JobScheduler::start) starts it, so
//! it runs wherever jobs do: in the app, with or without a window, and in
//! `haruspex-server`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::core::HaruspexCore;
use crate::db::GitHubRequestRow;
use crate::jobs::runner::JobRunner;
use crate::jobs::scheduler::is_paused_by_lean;
use crate::scope::UserScope;
use crate::sync_util::LockExt;
use crate::time_util::now_ms;

use super::config::parse_config;
use super::fix::FIX_TIMEOUT_MS;
use super::github;

/// How often each job is looked at.
pub const POLL: Duration = Duration::from_secs(5 * 60);
/// The first wait after GitHub's rate limit, and the longest.
const BACKOFF_MIN: Duration = Duration::from_secs(10 * 60);
const BACKOFF_MAX: Duration = Duration::from_secs(60 * 60);

/// Whether an unfinished request calls for a run: any but a fix whose
/// coding run is still going (and not yet over its time).
/// `last_fix_status` is the status of the newest run of a coding job.
fn open_rows_need_a_run(
    rows: &[GitHubRequestRow],
    last_fix_status: impl Fn(i64) -> Option<String>,
    now: i64,
) -> bool {
    rows.iter().any(|row| {
        if row.state != "fixing" {
            return true;
        }
        let Some(job_id) = row.chained_job_id else {
            return true;
        };
        let going = last_fix_status(job_id)
            .is_some_and(|s| matches!(s.as_str(), "queued" | "running" | "needs_input"));
        !going || now - row.state_at > FIX_TIMEOUT_MS
    })
}

/// Whether GitHub's error is its rate limit.
fn is_rate_limited(error: &str) -> bool {
    let e = error.to_ascii_lowercase();
    e.contains("rate limit")
        || e.contains("403")
        || e.contains("429")
        || e.contains("too many requests")
}

/// One job's wait after GitHub's rate limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Backoff {
    until: Instant,
    next: Duration,
}

impl Backoff {
    /// The wait after one more rate limit, from `now`.
    fn after(previous: Option<Backoff>, now: Instant) -> Backoff {
        let wait = previous.map_or(BACKOFF_MIN, |b| b.next);
        Backoff {
            until: now + wait,
            next: (wait * 2).min(BACKOFF_MAX),
        }
    }
}

/// Why a look ended without a run.
#[derive(Debug, PartialEq, Eq)]
enum Look {
    Run,
    Quiet,
    RateLimited,
}

/// The running poll: each job's back-off, keyed by its owner and id.
pub struct GitHubWatch {
    core: Arc<HaruspexCore>,
    runner: Arc<JobRunner>,
    backoff: std::sync::Mutex<HashMap<(Option<String>, i64), Backoff>>,
}

impl GitHubWatch {
    pub fn new(core: Arc<HaruspexCore>, runner: Arc<JobRunner>) -> Self {
        Self {
            core,
            runner,
            backoff: Default::default(),
        }
    }

    /// Poll until `cancel`, on the current Tokio runtime. The first look is
    /// one [`POLL`] after the start: the schedule covers the start.
    pub fn start(self: Arc<Self>, cancel: CancellationToken) {
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(POLL) => {}
                }
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    started = self.tick() => {
                        if started > 0 {
                            log::info!("github_requests: the poll started {started} run(s)");
                        }
                    }
                }
            }
        });
    }

    /// One look at every user's GitHub requests jobs. Returns how many runs
    /// it started.
    pub async fn tick(&self) -> usize {
        let mut started = 0;
        let mut seen = Vec::new();
        for scope in self.core.scopes.all() {
            let jobs = match scope.db.list_jobs() {
                Ok(jobs) => jobs,
                Err(e) => {
                    log::warn!("github_requests: the poll couldn't list jobs: {e}");
                    continue;
                }
            };
            for job in jobs
                .iter()
                .filter(|j| j.job_type == "github_requests" && j.archived_at.is_none())
            {
                let key = (scope.user_id().map(String::from), job.id);
                seen.push(key.clone());
                if self.backing_off(&key) {
                    continue;
                }
                match self.look(&scope, job.id).await {
                    Look::Run => {
                        self.backoff.lock_or_recover().remove(&key);
                        match self.runner.run_now(&scope, job.id, "github") {
                            Ok(run_id) => {
                                log::info!("github_requests: job {} polled (run {run_id})", job.id);
                                started += 1;
                            }
                            Err(e) => {
                                log::warn!("github_requests: job {} didn't start: {e}", job.id)
                            }
                        }
                    }
                    Look::Quiet => {
                        self.backoff.lock_or_recover().remove(&key);
                    }
                    Look::RateLimited => {
                        let mut backoff = self.backoff.lock_or_recover();
                        let b = Backoff::after(backoff.get(&key).copied(), Instant::now());
                        log::warn!(
                            "github_requests: GitHub's rate limit; job {} waits {} min",
                            job.id,
                            (b.until - Instant::now()).as_secs() / 60
                        );
                        backoff.insert(key, b);
                    }
                }
            }
        }
        // Forget the jobs that are gone.
        self.backoff
            .lock_or_recover()
            .retain(|key, _| seen.contains(key));
        started
    }

    fn backing_off(&self, key: &(Option<String>, i64)) -> bool {
        self.backoff
            .lock_or_recover()
            .get(key)
            .is_some_and(|b| Instant::now() < b.until)
    }

    /// Whether `scope`'s job `job_id` may have something to do.
    async fn look(&self, scope: &UserScope, job_id: i64) -> Look {
        if self.runner.is_busy(scope, job_id) || is_paused_by_lean(&self.core.db, "github_requests")
        {
            return Look::Quiet;
        }
        let Ok(job) = scope.db.get_job(job_id) else {
            return Look::Quiet;
        };
        if !job.working_dir.trim().is_empty() {
            // The run would fail on it; the schedule's run says why.
            return Look::Quiet;
        }
        let open = scope.db.github_requests_open(job_id).unwrap_or_default();
        let last_fix_status = |id: i64| {
            let runs = scope.db.list_job_runs(id).ok()?;
            runs.into_iter().next().map(|r| r.status)
        };
        if open_rows_need_a_run(&open, last_fix_status, now_ms()) {
            return Look::Run;
        }
        let config = job
            .type_config
            .as_deref()
            .and_then(|t| serde_json::from_str(t).ok())
            .unwrap_or(serde_json::Value::Null);
        let repos = parse_config(&config).listed();
        if repos.is_empty() {
            return Look::Quiet;
        }
        // Not running, or not theirs to use: nothing to look with.
        let Ok(gh) = github::connect(&self.core.db, self.core.tools.mcp_bridge(), scope) else {
            return Look::Quiet;
        };
        for listed in repos {
            let cursor = match scope.db.github_request_cursor_get(job_id, &listed.repo) {
                Ok(Some(cursor)) => cursor,
                Ok(None) => return Look::Run,
                Err(_) => continue,
            };
            match gh.has_changed_issue(&listed.repo, cursor).await {
                Ok(true) => return Look::Run,
                Ok(false) => {}
                Err(e) if is_rate_limited(&e) => return Look::RateLimited,
                Err(e) => log::warn!(
                    "github_requests: the poll couldn't read {} for job {job_id}: {e}",
                    listed.repo
                ),
            }
        }
        Look::Quiet
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(state: &str, chained_job_id: Option<i64>, state_at: i64) -> GitHubRequestRow {
        GitHubRequestRow {
            id: 1,
            job_id: 1,
            repo: "o/r".into(),
            issue_number: 1,
            comment_id: 1,
            comment_url: String::new(),
            verb: "fix".into(),
            notes: String::new(),
            state: state.into(),
            reason: None,
            claim_nonce: None,
            claim_comment_id: None,
            post_nonce: None,
            result_text: None,
            result_comment_url: None,
            pr_number: None,
            pr_url: None,
            branch: None,
            base_ref: None,
            worktree: None,
            run_id: None,
            chained_job_id,
            attempts: 0,
            created_at: 0,
            claimed_at: None,
            state_at,
            updated_at: state_at,
        }
    }

    fn status(s: &str) -> Option<String> {
        Some(s.to_string())
    }

    #[test]
    fn an_open_request_calls_for_a_run_unless_its_fix_is_still_going() {
        let now = 10 * 60 * 60 * 1000;
        let none = |_| None;
        assert!(!open_rows_need_a_run(&[], none, now));
        assert!(open_rows_need_a_run(&[row("queued", None, now)], none, now));
        let fixing = [row("fixing", Some(9), now - 1000)];
        assert!(!open_rows_need_a_run(&fixing, |_| status("running"), now));
        assert!(!open_rows_need_a_run(
            &fixing,
            |_| status("needs_input"),
            now
        ));
        assert!(open_rows_need_a_run(&fixing, |_| status("succeeded"), now));
        assert!(open_rows_need_a_run(&fixing, none, now));
        // A coding run past its time is stopped by the next run.
        let old = [row("fixing", Some(9), now - FIX_TIMEOUT_MS - 1)];
        assert!(open_rows_need_a_run(&old, |_| status("running"), now));
    }

    #[test]
    fn the_rate_limit_is_told_from_other_errors() {
        assert!(is_rate_limited(
            "GET https://api.github.com/...: 403 API rate limit exceeded"
        ));
        assert!(is_rate_limited("You have exceeded a secondary rate limit"));
        assert!(is_rate_limited("429 Too Many Requests"));
        assert!(!is_rate_limited("404 Not Found"));
        assert!(!is_rate_limited("connection refused"));
    }

    #[test]
    fn the_backoff_doubles_to_an_hour() {
        let now = Instant::now();
        let mut b = None;
        let mut waits = Vec::new();
        for _ in 0..5 {
            let next = Backoff::after(b, now);
            waits.push((next.until - now).as_secs() / 60);
            b = Some(next);
        }
        assert_eq!(waits, vec![10, 20, 40, 60, 60]);
    }
}
