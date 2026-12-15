//! GitHub requests: act on `/haruspex investigate` and `/haruspex fix`
//! comments the token owner leaves on issues in the listed repos. A port of
//! `src/lib/agent/jobs/types/github-requests/` (#1541). The desktop window
//! still runs this type: a fix chains an `autonomous_coding` job, which the
//! window runs too, so the two switch over together.
//!
//! Two steps.
//! - Check (no model): pick up what an earlier run left open, then read each
//!   repo's issues changed since its last clean poll and sort every new
//!   trigger with [`triage::decide`]. Each trigger gets a row, ignored ones
//!   included, so none is looked at twice.
//! - Work: one request at a time. Claim it with a marked "picked up" comment
//!   (when two computers run the job, the older claim wins), then
//!   investigate it in a fresh worktree with read-only tools and post the
//!   findings, or fix it ([`fix`]): a confined coding job, checks with the
//!   network off, a guarded push and a draft pull request.
//!
//! Every state change is written to `github_requests` before the action it
//! guards, and every post carries a nonce stored first, so a run cut off
//! anywhere resumes without a second claim or a second post.
//!
//! GitHub is the catalog's GitHub MCP server, called with no model
//! ([`github`]); the worktrees are the host's git ([`JobWorktreeHost`]).

pub mod checks;
pub mod config;
mod fix;
pub mod github;
pub mod prompt;
pub mod triage;
pub mod trigger;

use std::sync::Arc;

use chrono::{Local, TimeZone};
use serde_json::{json, Value};

use crate::db::{GitHubRequestPatch, GitHubRequestRow, NewGitHubRequest};
use crate::job_worktree::{job_worktree_key, JobWorktree, JobWorktreeHost};
use crate::jobs::pipelines::{PipelineContext, PipelineOutcome, TurnSpec, TurnTools};
use crate::time_util::now_ms;

use config::{parse_config, GitHubRequestsConfig};
use github::{ChangedIssue, GitHub, ThreadComment};
use prompt::{fit_findings, investigate_message, INVESTIGATE_TOOLS, SYSTEM_PROMPT};
use triage::{decide, TriageInput};
use trigger::{claim_marker, parse_claim, parse_trigger};

/// The run's steps.
pub const CHECK: i64 = 0;
pub const WORK: i64 = 1;
/// Retries of a cut-off or failed step; the next Check after the last gives up.
pub const MAX_ATTEMPTS: i64 = 2;
/// A poll looks this far behind its cursor, for issues GitHub updated late.
pub const POLL_OVERLAP_MS: i64 = 10 * 60 * 1000;
/// The longest error text a "Couldn't finish" comment quotes.
const FAILURE_CHARS: usize = 200;

pub fn plan_step_prompts() -> Vec<String> {
    vec!["Check".into(), "Work".into()]
}

/// What a row's state gives up with when its last failed try left no reason.
fn state_reason(state: &str) -> Option<&'static str> {
    Some(match state {
        "claiming" | "posting" => "post_failed",
        "investigating" | "planning_fix" | "fixing" => "run_failed",
        "verifying" => "verify_failed",
        "pushing" => "push_failed",
        _ => return None,
    })
}

/// What the issue is told when a claimed row in this state runs out of tries.
fn give_up_note(state: &str) -> Option<&'static str> {
    Some(match state {
        "investigating" => "the investigation was cut off",
        "planning_fix" => "the fix plan was cut off",
        "fixing" => "the coding run couldn't be started",
        "verifying" => "the checks were cut off",
        "pushing" => "the push was cut off",
        _ => return None,
    })
}

fn label(row: &GitHubRequestRow) -> String {
    format!("{}#{}", row.repo, row.issue_number)
}

fn nonce() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// The first line of an error, cut short, for a comment.
fn short_error(message: &str) -> String {
    let line = message.lines().next().unwrap_or("").trim();
    let line = if line.is_empty() {
        "unknown error"
    } else {
        line
    };
    if line.chars().count() > FAILURE_CHARS {
        let cut: String = line.chars().take(FAILURE_CHARS - 1).collect();
        format!("{cut}…")
    } else {
        line.to_string()
    }
}

/// ms of the local midnight that began the day `now_ms` is in.
fn local_midnight(now_ms: i64) -> i64 {
    let Some(now) = Local.timestamp_millis_opt(now_ms).single() else {
        return now_ms;
    };
    now.date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|m| Local.from_local_datetime(&m).earliest())
        .map(|m| m.timestamp_millis())
        .unwrap_or(now_ms)
}

#[derive(Default)]
struct Counts {
    posted: i64,
    failed: i64,
    ignored: i64,
}

/// One run's state, passed to each part of it.
struct Run<'a> {
    ctx: &'a PipelineContext,
    gh: GitHub,
    worktrees: Option<Arc<dyn JobWorktreeHost>>,
    config: GitHubRequestsConfig,
    owner: String,
    host: String,
    counts: Counts,
    /// Posted requests, for the Home card's "notify on new items".
    items: Vec<Value>,
    check_log: Vec<String>,
    work_log: Vec<String>,
    /// Whether this machine's network sandbox works, once asked; fix needs it.
    sandbox: Option<bool>,
}

/// An error from a step: the run's cancellation, which stops the run, or
/// anything else, which stops only the request.
fn cancelled(ctx: &PipelineContext, e: String) -> Result<String, String> {
    if ctx.cancel.is_cancelled() {
        Err(crate::jobs::pipelines::CANCELLED.into())
    } else {
        Ok(e)
    }
}

impl Run<'_> {
    /// The job's owner's tables, where their requests are.
    fn db(&self) -> &crate::db::UserDb {
        &self.ctx.scope.db
    }

    fn job_id(&self) -> i64 {
        self.ctx.job.id
    }

    /// Write `patch` and return the row as it now is.
    fn patch(
        &self,
        row: &GitHubRequestRow,
        patch: GitHubRequestPatch,
    ) -> Result<GitHubRequestRow, String> {
        self.db().github_request_update(row.id, &patch)?;
        self.db()
            .github_request_get(row.id)?
            .ok_or_else(|| format!("request {} is gone", row.id))
    }

    fn set_state(
        &self,
        row: &GitHubRequestRow,
        state: &str,
        mut patch: GitHubRequestPatch,
    ) -> Result<GitHubRequestRow, String> {
        patch.state = Some(state.into());
        self.patch(row, patch)
    }

    /// A failed row, counted and logged.
    fn fail(&mut self, row: &GitHubRequestRow, reason: &str, why: &str) -> Result<(), String> {
        self.set_state(
            row,
            "failed",
            GitHubRequestPatch {
                reason: Some(reason.into()),
                ..Default::default()
            },
        )?;
        self.counts.failed += 1;
        self.work_log
            .push(format!("- {}: failed ({why}).", label(row)));
        Ok(())
    }

    /// Remove a request's worktree, logging rather than failing.
    async fn drop_worktree(&self, row: &GitHubRequestRow) -> Result<GitHubRequestRow, String> {
        let Some(path) = row.worktree.as_deref() else {
            return Ok(row.clone());
        };
        if let Some(host) = &self.worktrees {
            if let Err(e) = host.remove(path).await {
                log::warn!("github_requests: worktree removal failed: {e}");
            }
        }
        self.patch(
            row,
            GitHubRequestPatch {
                worktree: Some(String::new()),
                ..Default::default()
            },
        )
    }

    /// Post a note on the request's issue. Best effort: the row fails either way.
    async fn post_note(&mut self, row: &GitHubRequestRow, body: &str) {
        if let Err(e) = self
            .gh
            .post_comment(&row.repo, row.issue_number, body, &nonce())
            .await
        {
            self.work_log.push(format!(
                "- {}: couldn't post the failure note ({e}).",
                label(row)
            ));
        }
    }

    /// Tell the issue the request couldn't be finished.
    async fn post_failure(&mut self, row: &GitHubRequestRow, message: &str) {
        let body = format!("Couldn't finish: {}", short_error(message));
        self.post_note(row, &body).await;
    }

    /// Make the row's worktree, replacing any it had. `None` (and the row
    /// failed) when it couldn't.
    async fn make_worktree(
        &mut self,
        row: &GitHubRequestRow,
    ) -> Result<Option<(GitHubRequestRow, JobWorktree)>, String> {
        let row = self.drop_worktree(row).await?;
        let made = match (&self.worktrees, self.config.checkout_for(&row.repo)) {
            (None, _) => Err("this computer can't make worktrees".to_string()),
            (_, None) => Err(format!("{} is no longer listed in the job", row.repo)),
            (Some(host), Some(checkout)) => {
                if host
                    .find_checkout(&row.repo, std::slice::from_ref(&checkout))
                    .await
                    .is_none()
                {
                    Err(format!("{checkout} is not a checkout of {}", row.repo))
                } else {
                    let name = row.repo.split('/').nth(1).unwrap_or(&row.repo);
                    let key = job_worktree_key(name, row.issue_number, row.id);
                    host.create(&checkout, &key).await
                }
            }
        };
        match made {
            Ok(wt) => {
                if let Some(warning) = &wt.warning {
                    self.work_log.push(format!("- {}: {warning}", label(&row)));
                }
                let row = self.patch(
                    &row,
                    GitHubRequestPatch {
                        worktree: Some(wt.path.clone()),
                        ..Default::default()
                    },
                )?;
                Ok(Some((row, wt)))
            }
            Err(e) => {
                self.post_failure(&row, &format!("couldn't make a worktree: {e}"))
                    .await;
                self.fail(&row, "worktree_failed", &e)?;
                Ok(None)
            }
        }
    }

    // ── Check ───────────────────────────────────────────────────────────

    /// Rows an earlier run left open, counted as a try each. Returns those to
    /// work again; ones out of tries fail, with a note on the issue when it
    /// was the work that kept failing. A fix whose coding run is still going
    /// is left alone and costs no try. A failed fix keeps its worktree.
    async fn resume(&mut self) -> Result<Vec<GitHubRequestRow>, String> {
        let mut again = Vec::new();
        for row in self.db().github_requests_open(self.job_id())? {
            self.ctx.check_cancelled()?;
            if row.state == "queued" {
                again.push(row);
                continue;
            }
            if row.state == "fixing" {
                match self.settle_fixing(&row).await? {
                    fix::Settled::Wait | fix::Settled::Done => continue,
                    fix::Settled::Verify(row) => {
                        again.push(*row);
                        continue;
                    }
                    fix::Settled::Restart => {}
                }
            }
            let Some(reason) = state_reason(&row.state) else {
                continue;
            };
            let mut row = self.patch(
                &row,
                GitHubRequestPatch {
                    attempts: Some(row.attempts + 1),
                    ..Default::default()
                },
            )?;
            if row.attempts <= MAX_ATTEMPTS {
                again.push(row);
                continue;
            }
            if row.verb != "fix" {
                row = self.drop_worktree(&row).await?;
            }
            let why = row.reason.clone().unwrap_or_else(|| reason.into());
            if let Some(note) = give_up_note(&row.state) {
                if row.claimed_at.is_some() {
                    let text = row.result_text.clone().unwrap_or_else(|| note.into());
                    self.post_failure(&row, &text).await;
                }
            }
            self.fail(
                &row,
                &why,
                &format!("gave up after {} tries", MAX_ATTEMPTS + 1),
            )?;
        }
        Ok(again)
    }

    /// Record one comment's trigger, if it has a new one. Its row when it was queued.
    async fn sort_comment(
        &mut self,
        repo: &str,
        issue: &ChangedIssue,
        c: &ThreadComment,
        now: i64,
    ) -> Result<Option<GitHubRequestRow>, String> {
        let trigger = if c.is_haruspex {
            None
        } else {
            parse_trigger(&c.body)
        };
        let Some(trigger) = trigger else {
            return Ok(None);
        };
        let job_id = self.job_id();
        if self.db().github_request_by_comment(job_id, c.id)?.is_some() {
            return Ok(None);
        }
        let listed: Vec<String> = self.config.listed().into_iter().map(|r| r.repo).collect();
        let fix_available = trigger.verb == "fix" && self.fix_available().await;
        let decision = decide(&TriageInput {
            author: &c.author,
            created_at: c.created_at,
            updated_at: c.updated_at,
            in_store: false,
            owner_login: &self.owner,
            job_created_at: self.ctx.job.created_at,
            repo,
            listed_repos: &listed,
            is_pull_request: issue.is_pull_request,
            verb: &trigger.verb,
            fix_available,
            issue_busy: self
                .db()
                .github_requests_active_for_issue(job_id, repo, issue.number)?,
            // Read fresh, so triggers queued earlier in this poll count.
            claimed_today: self
                .db()
                .github_requests_count_since(job_id, local_midnight(now))?,
            daily_limit: self.config.daily_limit,
        });
        let id = self.db().github_request_insert(&NewGitHubRequest {
            job_id,
            repo: repo.into(),
            issue_number: issue.number,
            comment_id: c.id,
            comment_url: c.url.clone(),
            verb: trigger.verb.clone(),
            notes: trigger.notes,
            state: if decision.is_ok() {
                "queued"
            } else {
                "ignored"
            }
            .into(),
            reason: decision.err().map(String::from),
            run_id: Some(self.ctx.run_id),
        })?;
        let Some(id) = id else {
            return Ok(None);
        };
        let place = format!("{repo}#{}", issue.number);
        if let Err(reason) = decision {
            self.counts.ignored += 1;
            // Strangers' comments aren't logged: anyone can write one.
            if reason != "not_owner" {
                self.check_log
                    .push(format!("- Ignored a request on {place}: {reason}."));
            }
            return Ok(None);
        }
        self.check_log
            .push(format!("- Queued \"{}\" on {place}.", trigger.verb));
        self.db().github_request_get(id)
    }

    /// Sort the new triggers in one repo's changed issues.
    async fn poll_repo(&mut self, repo: &str, now: i64) -> Result<Vec<GitHubRequestRow>, String> {
        let job = &self.ctx.job;
        let since = match self.db().github_request_cursor_get(job.id, repo)? {
            Some(cursor) => cursor - POLL_OVERLAP_MS,
            None => job.created_at,
        };
        let mut queued = Vec::new();
        for issue in self.gh.changed_issues(repo, since).await? {
            self.ctx.check_cancelled()?;
            let thread = self.gh.issue_thread(repo, issue.number).await?;
            for c in &thread.comments {
                if let Some(row) = self.sort_comment(repo, &issue, c, now).await? {
                    queued.push(row);
                }
            }
        }
        Ok(queued)
    }

    /// The Check step: the rows to work, in comment order.
    async fn check(&mut self) -> Result<Vec<GitHubRequestRow>, String> {
        let mut to_work = self.resume().await?;
        for listed in self.config.listed() {
            self.ctx.check_cancelled()?;
            // Recorded before reading: anything newer is the next poll's.
            let now = now_ms();
            match self.poll_repo(&listed.repo, now).await {
                Ok(rows) => {
                    to_work.extend(rows);
                    self.db()
                        .github_request_cursor_set(self.job_id(), &listed.repo, now)?;
                }
                Err(e) => {
                    let e = cancelled(self.ctx, e)?;
                    self.check_log.push(format!(
                        "- Couldn't read {}: {e}. The next check tries again.",
                        listed.repo
                    ));
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        to_work.retain(|r| seen.insert(r.id));
        to_work.sort_by_key(|r| r.comment_id);
        Ok(to_work)
    }

    // ── Work ────────────────────────────────────────────────────────────

    /// Claim a queued or claiming row. The row in `investigating` (or
    /// `planning_fix`) when this computer has it; `None` when it stopped: claimed elsewhere, or waiting
    /// for the next Check.
    async fn claim(&mut self, row: GitHubRequestRow) -> Result<Option<GitHubRequestRow>, String> {
        let mut row = self.set_state(
            &row,
            "claiming",
            GitHubRequestPatch {
                run_id: Some(self.ctx.run_id),
                ..Default::default()
            },
        )?;
        let mut thread = self.gh.issue_thread(&row.repo, row.issue_number).await?;
        let ours = |comments: &[ThreadComment], n: Option<&str>| {
            n.is_some_and(|n| {
                comments
                    .iter()
                    .any(|c| parse_claim(&c.body).is_some_and(|cl| cl.nonce == n))
            })
        };
        // A claim post that never landed: claim again, with a new nonce.
        if row.claim_nonce.is_some()
            && !ours(&thread.comments, row.claim_nonce.as_deref())
            && row.claim_comment_id.is_none()
        {
            row = self.patch(
                &row,
                GitHubRequestPatch {
                    claim_nonce: Some(String::new()),
                    ..Default::default()
                },
            )?;
        }
        if row.claim_nonce.is_none() {
            let n = nonce();
            row = self.patch(
                &row,
                GitHubRequestPatch {
                    claim_nonce: Some(n.clone()),
                    ..Default::default()
                },
            )?;
            let doing = if row.verb == "fix" {
                "Working on a fix."
            } else {
                "Investigating."
            };
            let body = format!(
                "{}\nPicked up on `{}`. {doing}",
                claim_marker(row.comment_id, &n),
                self.host
            );
            match self
                .gh
                .post_comment(&row.repo, row.issue_number, &body, &n)
                .await
            {
                Ok(posted) => {
                    row = self.patch(
                        &row,
                        GitHubRequestPatch {
                            claim_comment_id: Some(posted.id),
                            ..Default::default()
                        },
                    )?;
                }
                Err(e) => {
                    let e = cancelled(self.ctx, e)?;
                    self.patch(
                        &row,
                        GitHubRequestPatch {
                            reason: Some("post_failed".into()),
                            ..Default::default()
                        },
                    )?;
                    self.work_log
                        .push(format!("- {}: couldn't post the claim ({e}).", label(&row)));
                    return Ok(None);
                }
            }
            thread = self.gh.issue_thread(&row.repo, row.issue_number).await?;
        }
        let winner = winning_claim(&self.owner, &thread.comments, row.comment_id);
        if winner.is_none() || !ours(&thread.comments, row.claim_nonce.as_deref()) {
            // GitHub hasn't shown our claim yet; the next Check looks again.
            self.work_log.push(format!(
                "- {}: waiting for the claim to show on GitHub.",
                label(&row)
            ));
            return Ok(None);
        }
        if winner.as_deref() != row.claim_nonce.as_deref() {
            self.set_state(
                &row,
                "ignored",
                GitHubRequestPatch {
                    reason: Some("claimed_elsewhere".into()),
                    ..Default::default()
                },
            )?;
            self.counts.ignored += 1;
            self.work_log
                .push(format!("- {}: another computer picked it up.", label(&row)));
            return Ok(None);
        }
        let next = if row.verb == "fix" {
            "planning_fix"
        } else {
            "investigating"
        };
        Ok(Some(self.set_state(
            &row,
            next,
            GitHubRequestPatch {
                claimed_at: Some(now_ms()),
                reason: Some(String::new()),
                ..Default::default()
            },
        )?))
    }

    /// Run the investigate turn. The row in `posting` with its findings, or
    /// `None` to retry.
    async fn investigate(
        &mut self,
        row: GitHubRequestRow,
    ) -> Result<Option<GitHubRequestRow>, String> {
        let Some((row, _)) = self.make_worktree(&row).await? else {
            return Ok(None);
        };
        let outcome = self.investigate_in(&row).await;
        // The worktree goes whatever happened; a cancelled run leaves the row
        // investigating, for the next run.
        let dropped = self.drop_worktree(&row).await;
        let row = match outcome {
            Ok(findings) => self.set_state(
                &row,
                "posting",
                GitHubRequestPatch {
                    result_text: Some(findings),
                    reason: Some(String::new()),
                    ..Default::default()
                },
            )?,
            Err(e) => {
                let msg = cancelled(self.ctx, e)?;
                // Kept for the failure note, should the last retry fail too.
                self.patch(
                    &row,
                    GitHubRequestPatch {
                        reason: Some("run_failed".into()),
                        result_text: Some(short_error(&msg)),
                        ..Default::default()
                    },
                )?;
                self.work_log.push(format!(
                    "- {}: the investigation failed ({msg}); it will be retried.",
                    label(&row)
                ));
                return Ok(None);
            }
        };
        dropped?;
        Ok(Some(row))
    }

    async fn investigate_in(&self, row: &GitHubRequestRow) -> Result<String, String> {
        let thread = self.gh.issue_thread(&row.repo, row.issue_number).await?;
        let mut spec = TurnSpec::new(
            "investigate",
            SYSTEM_PROMPT,
            investigate_message(&row.repo, &row.notes, &thread, row.comment_id),
        );
        spec.tools = TurnTools::Only(INVESTIGATE_TOOLS);
        spec.workdir = row.worktree.as_ref().map(Into::into);
        let turn = self.ctx.run(spec).await?;
        let findings = fit_findings(&turn.final_answer);
        if findings.is_empty() {
            return Err("the investigation produced no answer".into());
        }
        Ok(findings)
    }

    fn footer(&self, fix: bool) -> String {
        let (model, host) = (&self.ctx.descriptor.model_id, &self.host);
        let how = if fix {
            format!("Fixed by {model} on `{host}`, with the network off.")
        } else {
            format!("Investigated by {model} on `{host}`, reading the code only.")
        };
        format!("\n\n---\n<sub>{how}</sub>")
    }

    /// Post a posting row's findings, or a fix's pull request link, once.
    async fn post(&mut self, row: GitHubRequestRow) -> Result<(), String> {
        let fix = row.pr_url.is_some();
        let mut url = None;
        let row = match row.post_nonce.clone() {
            // A resumed row: its post may have landed before the run was cut off.
            Some(n) => {
                url = self
                    .gh
                    .find_post(&row.repo, row.issue_number, &n)
                    .await?
                    .map(|c| c.url);
                row
            }
            None => self.patch(
                &row,
                GitHubRequestPatch {
                    post_nonce: Some(nonce()),
                    ..Default::default()
                },
            )?,
        };
        let url = match url {
            Some(url) => url,
            None => {
                let body = format!(
                    "{}{}",
                    row.result_text.as_deref().unwrap_or(""),
                    self.footer(fix)
                );
                let n = row.post_nonce.clone().unwrap_or_default();
                match self
                    .gh
                    .post_comment(&row.repo, row.issue_number, &body, &n)
                    .await
                {
                    Ok(posted) => posted.url,
                    Err(e) => {
                        let e = cancelled(self.ctx, e)?;
                        self.patch(
                            &row,
                            GitHubRequestPatch {
                                reason: Some("post_failed".into()),
                                ..Default::default()
                            },
                        )?;
                        self.work_log.push(format!(
                            "- {}: couldn't post the result ({e}).",
                            label(&row)
                        ));
                        return Ok(());
                    }
                }
            }
        };
        let mut row = self.set_state(
            &row,
            if fix { "pr_opened" } else { "posted" },
            GitHubRequestPatch {
                result_comment_url: Some(url.clone()),
                reason: Some(String::new()),
                ..Default::default()
            },
        )?;
        let item_url = if fix {
            row = self.drop_worktree(&row).await?;
            row.pr_url.clone().unwrap_or_default()
        } else {
            url
        };
        self.counts.posted += 1;
        self.items
            .push(json!({ "id": row.id.to_string(), "title": label(&row), "url": item_url }));
        let done = if fix {
            format!("posted {item_url}")
        } else {
            "posted the findings".into()
        };
        self.work_log.push(format!("- {}: {done}.", label(&row)));
        Ok(())
    }

    /// Take one row as far as it goes this run. A GitHub error leaves it in
    /// its state for the next Check, and the run goes on to the next row.
    async fn work(&mut self, row: GitHubRequestRow) -> Result<(), String> {
        self.ctx.check_cancelled()?;
        let label = label(&row);
        if let Err(e) = self.work_row(row).await {
            let e = cancelled(self.ctx, e)?;
            self.work_log
                .push(format!("- {label}: {e}. The next check tries again."));
        }
        Ok(())
    }

    async fn work_row(&mut self, row: GitHubRequestRow) -> Result<(), String> {
        let mut next = Some(row);
        if let Some(r) = next.take_if(|r| r.state == "queued" || r.state == "claiming") {
            next = self.claim(r).await?;
        }
        if let Some(r) = next.take_if(|r| r.state == "investigating") {
            next = self.investigate(r).await?;
        }
        if let Some(r) = next {
            next = self.run_fix_stages(r).await?;
        }
        if let Some(r) = next.take_if(|r| r.state == "posting") {
            self.post(r).await?;
        }
        Ok(())
    }

    /// Drop old finished rows, and any worktree or coding job one of them still had.
    async fn prune(&self) {
        let pruned = match self.db().github_requests_prune(self.job_id()) {
            Ok(p) => p,
            Err(e) => {
                log::warn!("github_requests: prune failed: {e}");
                return;
            }
        };
        if let Some(host) = &self.worktrees {
            for path in &pruned.worktrees {
                if let Err(e) = host.remove(path).await {
                    log::warn!("github_requests: worktree removal failed: {e}");
                }
            }
        }
        for id in pruned.chained_job_ids {
            if let Err(e) = self.ctx.scope.db.delete_job(id) {
                log::warn!("github_requests: fix job {id} removal failed: {e}");
            }
        }
    }
}

/// The winning claim's nonce for `comment_id`: the owner's oldest, ties to
/// the lower id.
fn winning_claim(owner: &str, comments: &[ThreadComment], comment_id: i64) -> Option<String> {
    comments
        .iter()
        .filter(|c| c.author.eq_ignore_ascii_case(owner))
        .filter_map(|c| parse_claim(&c.body).map(|claim| (c, claim)))
        .filter(|(_, claim)| claim.comment_id == comment_id)
        .min_by_key(|(c, _)| (c.created_at, c.id))
        .map(|(_, claim)| claim.nonce)
}

/// The checks before anything is read: the config, the server, who we are.
async fn prepare(ctx: &PipelineContext) -> Result<Run<'_>, String> {
    if !ctx.job.working_dir.trim().is_empty() {
        return Err(
            "A GitHub requests job has no working directory. Clear it in the editor.".into(),
        );
    }
    let config = parse_config(&ctx.type_config());
    if config.listed().is_empty() {
        return Err("This job lists no repositories.".into());
    }
    let gh = github::connect(
        &ctx.core.db,
        ctx.core.tools.mcp_bridge(),
        ctx.scope.user_id(),
    )?;
    let owner = gh.owner_login().await?;
    Ok(Run {
        ctx,
        gh,
        worktrees: ctx.core.job_worktree_host(),
        config,
        owner,
        host: crate::host_util::host_name(),
        counts: Counts::default(),
        items: Vec::new(),
        check_log: Vec::new(),
        work_log: Vec::new(),
        sandbox: None,
    })
}

pub async fn run(ctx: &PipelineContext) -> Result<PipelineOutcome, String> {
    ctx.start_step(CHECK, "Check");
    ctx.emit_progress("Checking issues for requests");
    let mut run = prepare(ctx).await?;
    let to_work = run.check().await?;
    let check_log = run.check_log.join("\n");
    ctx.finish_step(
        CHECK,
        if check_log.is_empty() {
            "No new requests."
        } else {
            &check_log
        },
        None,
    );

    ctx.start_step(WORK, "Work");
    ctx.emit_progress("Working on requests");
    for row in to_work {
        if let Err(e) = run.work(row).await {
            ctx.note_failure_output(run.work_log.join("\n"));
            return Err(e);
        }
    }
    run.sweep_kept_worktrees().await;
    run.prune().await;
    let work_log = run.work_log.join("\n");
    ctx.finish_step(
        WORK,
        if work_log.is_empty() {
            "Nothing to do."
        } else {
            &work_log
        },
        None,
    );
    Ok(PipelineOutcome::with_result(json!({
        "items": run.items,
        "posted": run.counts.posted,
        "failed": run.counts.failed,
        "ignored": run.counts.ignored,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comment(id: i64, author: &str, body: &str, at: i64) -> ThreadComment {
        ThreadComment {
            id,
            author: author.into(),
            body: body.into(),
            created_at: at,
            updated_at: at,
            url: String::new(),
            is_haruspex: true,
        }
    }

    #[test]
    fn the_owners_oldest_claim_wins() {
        let comments = vec![
            comment(5, "tim", &claim_marker(1, "late"), 20),
            comment(4, "tim", &claim_marker(1, "early"), 10),
            comment(3, "mallory", &claim_marker(1, "fake"), 1),
            comment(2, "tim", &claim_marker(9, "other"), 1),
        ];
        assert_eq!(winning_claim("TIM", &comments, 1).as_deref(), Some("early"));
        assert_eq!(winning_claim("tim", &comments, 7), None);
        // A tie goes to the lower comment id.
        let tie = vec![
            comment(8, "tim", &claim_marker(1, "b"), 10),
            comment(7, "tim", &claim_marker(1, "a"), 10),
        ];
        assert_eq!(winning_claim("tim", &tie, 1).as_deref(), Some("a"));
    }

    #[test]
    fn errors_are_cut_to_one_short_line() {
        assert_eq!(short_error("boom\nstack"), "boom");
        assert_eq!(short_error("  \n"), "unknown error");
        let long = "x".repeat(300);
        assert_eq!(short_error(&long).chars().count(), FAILURE_CHARS);
    }

    #[test]
    fn midnight_is_today_at_zero_local_time() {
        let now = now_ms();
        let m = local_midnight(now);
        assert!(m <= now && now - m < 25 * 60 * 60 * 1000);
    }
}
