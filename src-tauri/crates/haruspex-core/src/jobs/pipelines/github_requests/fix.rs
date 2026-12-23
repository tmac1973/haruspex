//! `/haruspex fix`, after the claim. Each stage is a row state, so a run cut
//! off anywhere picks up at that stage.
//!
//! - `planning_fix`: a worktree on the request's branch, and a read-only turn
//!   that writes a one-phase plan with a Checks block into it.
//! - `fixing`: a confined `autonomous_coding` job carries the plan out. This
//!   run moves on; each later Check reads that job's latest run.
//! - `verifying`: Haruspex runs the plan's Checks itself, network off.
//! - `pushing`: the guarded push, then a draft pull request (or, for a
//!   follow-up, the open one), then the comment to post.
//!
//! A failed fix keeps its worktree, so the card can open it in Code; a week
//! later the sweep removes it.

use std::path::Path;

use serde_json::json;

use crate::db::{GitHubRequestPatch, GitHubRequestRow, JobInput};
use crate::jobs::pipelines::autonomous_coding::plan_parse::{parse_guided_plan, PlanFile};
use crate::jobs::pipelines::{TurnSpec, TurnTools};
use crate::time_util::now_ms;

use super::checks::{checks_block, checks_in_powershell, run_checks, ChecksResult};
use super::github::PullState;
use super::prompt::{
    fence_for, fix_plan_message, fix_plan_prompt, plan_goal, unwrap_plan, FIX_PLAN_DIR,
    FIX_PLAN_FILE, INVESTIGATE_TOOLS,
};
use super::{cancelled, label, short_error, Run};

/// A coding run still going this long after the row entered `fixing` is stopped.
pub const FIX_TIMEOUT_MS: i64 = 6 * 60 * 60 * 1000;
/// A failed fix's worktree is kept this long.
pub const KEEP_FAILED_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// The most rows the sweep looks at.
const SWEEP_ROWS: i64 = 500;

/// What a Check makes of a `fixing` row.
pub(super) enum Settled {
    /// Its coding run is still going.
    Wait,
    /// Start that run again, which counts a try.
    Restart,
    /// It has failed, and is done.
    Done,
    /// On to the checks: the row, now `verifying`.
    Verify(Box<GitHubRequestRow>),
}

/// The coding job's `type_config`.
pub fn fix_job_config() -> serde_json::Value {
    json!({
        "plan_dir": FIX_PLAN_DIR,
        "create_branch": false,
        "use_git": true,
        "confined": true,
        "web_research": false,
        "mute_preflight": true,
        // A fix's pull request holds the fix, not a rewritten README.
        "write_readme": false,
    })
}

/// Why a plan can't be used, or `None`.
pub fn plan_problem(plan: &str) -> Option<&'static str> {
    let files = [PlanFile {
        name: FIX_PLAN_FILE.into(),
        content: plan.into(),
    }];
    if parse_guided_plan(&files, FIX_PLAN_DIR).is_none() {
        return Some("the plan has no \"# Phase 01 — <title>\" heading");
    }
    if checks_block(plan).is_none() {
        return Some("the plan has no Checks block");
    }
    None
}

fn plan_path(worktree: &str) -> std::path::PathBuf {
    Path::new(worktree).join(FIX_PLAN_DIR).join(FIX_PLAN_FILE)
}

/// The fix plan, read back from the worktree.
fn read_plan(row: &GitHubRequestRow) -> Result<String, String> {
    let worktree = row
        .worktree
        .as_deref()
        .ok_or("the request has no worktree")?;
    std::fs::read_to_string(plan_path(worktree)).map_err(|e| format!("couldn't read the plan: {e}"))
}

fn pr_body(row: &GitHubRequestRow, goal: &str, subjects: &[String]) -> String {
    let mut lines = vec![format!("Fixes #{}", row.issue_number)];
    if !goal.is_empty() {
        lines.extend([String::new(), goal.to_string()]);
    }
    if !subjects.is_empty() {
        lines.push(String::new());
        lines.extend(subjects.iter().map(|s| format!("- {s}")));
    }
    lines.extend([
        String::new(),
        format!(
            "Made by Haruspex from {}. Build and tests ran with the network off.",
            row.comment_url
        ),
    ]);
    lines.join("\n")
}

impl Run<'_> {
    /// Whether `/haruspex fix` can run here: this computer's network sandbox
    /// works. Asked once a run, and only when a fix comes in.
    pub(super) async fn fix_available(&mut self) -> bool {
        if let Some(known) = self.sandbox {
            return known;
        }
        let ok = match self.ctx.command_host() {
            Some(host) => host.sandbox_probe().await.available,
            None => false,
        };
        self.sandbox = Some(ok);
        ok
    }

    // ── Branch ──────────────────────────────────────────────────────────

    /// The latest earlier row of this issue whose pull request is still open.
    async fn open_pr_row(
        &self,
        row: &GitHubRequestRow,
        rows: &[GitHubRequestRow],
    ) -> Result<Option<GitHubRequestRow>, String> {
        let prior = rows
            .iter()
            .filter(|r| r.id != row.id && r.pr_number.is_some() && r.branch.is_some())
            .max_by_key(|r| r.id);
        let Some(prior) = prior else {
            return Ok(None);
        };
        let state = self
            .gh
            .pull_request_state(&row.repo, prior.pr_number.unwrap_or_default())
            .await?;
        Ok((state == PullState::Open).then(|| prior.clone()))
    }

    /// Remove the kept worktree another row of this issue has `branch`
    /// checked out in. One with work in it, which may be the user's, stays
    /// that row's: the host then gives this request a stand-in for the branch.
    async fn free_branch(
        &mut self,
        rows: &[GitHubRequestRow],
        row: &GitHubRequestRow,
        branch: &str,
    ) -> Result<(), String> {
        for r in rows {
            if r.id == row.id || r.branch.as_deref() != Some(branch) {
                continue;
            }
            let Some(path) = r.worktree.as_deref() else {
                continue;
            };
            if let Some(host) = &self.worktrees {
                if !host.remove_if_unused(path).await? {
                    self.work_log.push(format!(
                        "- {}: kept the earlier request's worktree {path}, which has changes in it.",
                        label(row)
                    ));
                    continue;
                }
            }
            self.patch(
                r,
                GitHubRequestPatch {
                    worktree: Some(String::new()),
                    ..Default::default()
                },
            )?;
        }
        Ok(())
    }

    /// Make the worktree and check out the request's branch: the open pull
    /// request's branch for a follow-up, else `haruspex/issue-<N>`, or
    /// `haruspex/issue-<N>-<row id>` when that name is taken. `None` when it
    /// failed.
    async fn branch(&mut self, row: GitHubRequestRow) -> Result<Option<GitHubRequestRow>, String> {
        let rows = self
            .db()
            .github_requests_issue(self.job_id(), &row.repo, row.issue_number)?;
        let prior = self.open_pr_row(&row, &rows).await?;
        let Some((row, wt)) = self.make_worktree(&row).await? else {
            return Ok(None);
        };
        let (name, base_ref) = match &prior {
            Some(prior) => {
                let name = prior.branch.clone().unwrap_or_default();
                (name.clone(), format!("origin/{name}"))
            }
            None => {
                let plain = format!("haruspex/issue-{}", row.issue_number);
                let taken = wt.remote_haruspex_branches.contains(&plain)
                    || wt.local_haruspex_branches.contains(&plain);
                let name = if taken {
                    format!("{plain}-{}", row.id)
                } else {
                    plain
                };
                (name, format!("origin/{}", wt.default_branch))
            }
        };
        let branched = async {
            if prior.is_some() && wt.local_haruspex_branches.contains(&name) {
                self.free_branch(&rows, &row, &name).await?;
            }
            let host = self
                .worktrees
                .as_ref()
                .ok_or("this computer can't make worktrees")?;
            host.branch(
                row.worktree.as_deref().unwrap_or_default(),
                &name,
                &base_ref,
            )
            .await
        }
        .await;
        if let Err(e) = branched {
            let e = cancelled(self.ctx, e)?;
            self.post_failure(&row, &format!("couldn't make the branch: {e}"))
                .await;
            self.fail(&row, "worktree_failed", &e)?;
            return Ok(None);
        }
        let mut patch = GitHubRequestPatch {
            branch: Some(name),
            base_ref: Some(base_ref),
            ..Default::default()
        };
        if let Some(prior) = prior {
            patch.pr_number = prior.pr_number;
            patch.pr_url = Some(prior.pr_url.unwrap_or_default());
        }
        Ok(Some(self.patch(&row, patch)?))
    }

    // ── Plan ────────────────────────────────────────────────────────────

    /// Branch, plan, and make the coding job. The row in `fixing`, or `None`
    /// when it failed (and is retried by the next Check, when it was the plan).
    async fn plan_fix(
        &mut self,
        row: GitHubRequestRow,
    ) -> Result<Option<GitHubRequestRow>, String> {
        let Some(row) = self.branch(row).await? else {
            return Ok(None);
        };
        match self.plan_in(&row).await {
            Ok(job_id) => Ok(Some(self.set_state(
                &row,
                "fixing",
                GitHubRequestPatch {
                    chained_job_id: Some(job_id),
                    result_text: Some(String::new()),
                    reason: Some(String::new()),
                    ..Default::default()
                },
            )?)),
            Err(e) => {
                let msg = cancelled(self.ctx, e)?;
                self.patch(
                    &row,
                    GitHubRequestPatch {
                        reason: Some("run_failed".into()),
                        result_text: Some(short_error(&msg)),
                        ..Default::default()
                    },
                )?;
                self.work_log.push(format!(
                    "- {}: the fix plan failed ({msg}); it will be retried.",
                    label(&row)
                ));
                Ok(None)
            }
        }
    }

    /// The plan turn, the plan written into the worktree, and the coding job
    /// made. The job's id.
    async fn plan_in(&self, row: &GitHubRequestRow) -> Result<i64, String> {
        let worktree = row.worktree.clone().ok_or("the request has no worktree")?;
        let thread = self.gh.issue_thread(&row.repo, row.issue_number).await?;
        let mut spec = TurnSpec::new(
            "plan_fix",
            fix_plan_prompt(checks_in_powershell(Path::new(&worktree))),
            fix_plan_message(&row.repo, &row.notes, &thread, row.comment_id),
        );
        spec.tools = TurnTools::Only(INVESTIGATE_TOOLS);
        spec.workdir = Some(worktree.clone().into());
        let plan = unwrap_plan(&self.ctx.run(spec).await?.final_answer);
        if let Some(problem) = plan_problem(&plan) {
            return Err(problem.into());
        }
        let path = plan_path(&worktree);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("couldn't save the plan: {e}"))?;
        }
        std::fs::write(&path, format!("{plan}\n"))
            .map_err(|e| format!("couldn't save the plan: {e}"))?;
        self.create_fix_job(row, &worktree)
    }

    /// Make the coding job for `row`, working in its worktree on its branch,
    /// confined, and never making a branch of its own.
    fn create_fix_job(&self, row: &GitHubRequestRow, worktree: &str) -> Result<i64, String> {
        let parent = &self.ctx.job;
        self.ctx.scope.db.create_job(&JobInput {
            name: format!("GitHub request: {}#{}", row.repo, row.issue_number),
            description: Some(format!("A fix asked for in {}", row.comment_url)),
            working_dir: worktree.into(),
            auto_approve_tools: true,
            job_type: "autonomous_coding".into(),
            schedule_kind: "manual".into(),
            schedule_config: None,
            next_due_at: None,
            type_config: Some(fix_job_config().to_string()),
            model_remote_base_url: parent.model_remote_base_url.clone(),
            model_remote_api_key: parent.model_remote_api_key.clone(),
            model_remote_model_id: parent.model_remote_model_id.clone(),
            model_remote_context_size: parent.model_remote_context_size,
            model_remote_vision_supported: parent.model_remote_vision_supported,
            model_remote_api_key_id: parent.model_remote_api_key_id.clone(),
            model_advanced: parent.model_advanced.clone(),
            parent_job_id: Some(parent.id),
            parent_run_id: Some(self.ctx.run_id),
        })
    }

    // ── Fix ─────────────────────────────────────────────────────────────

    fn fix_job_exists(&self, job_id: Option<i64>) -> bool {
        job_id.is_some_and(|id| self.ctx.scope.db.get_job(id).is_ok())
    }

    /// Start the row's coding job. The row stays in `fixing` for later Checks.
    async fn start_fix(&mut self, row: &GitHubRequestRow) -> Result<(), String> {
        if !self.fix_job_exists(row.chained_job_id) {
            self.post_failure(row, "the coding job was deleted").await;
            return self.fail(row, "run_failed", "the coding job was deleted");
        }
        let job_id = row.chained_job_id.unwrap_or_default();
        match self.ctx.start_chained_run(job_id) {
            Ok(run_id) => {
                self.work_log.push(format!(
                    "- {}: started the fix (job {job_id}, run {run_id}).",
                    label(row)
                ));
                Ok(())
            }
            Err(e) => {
                log::warn!("github_requests: the coding job didn't start: {e}");
                self.post_failure(row, "the coding job couldn't start")
                    .await;
                self.fail(row, "run_failed", "the coding job couldn't start")
            }
        }
    }

    /// What a Check makes of a `fixing` row.
    pub(super) async fn settle_fixing(
        &mut self,
        row: &GitHubRequestRow,
    ) -> Result<Settled, String> {
        if !self.fix_job_exists(row.chained_job_id) {
            self.post_failure(row, "the coding job was deleted").await;
            self.fail(row, "run_failed", "the coding job was deleted")?;
            return Ok(Settled::Done);
        }
        let job_id = row.chained_job_id.unwrap_or_default();
        let last = self.ctx.scope.db.list_job_runs(job_id)?.into_iter().next();
        // No run (a stop before it started), or one the app closed under.
        let Some(last) = last.filter(|r| r.status != "interrupted") else {
            return Ok(Settled::Restart);
        };
        match last.status.as_str() {
            "queued" | "running" | "needs_input" => {
                if now_ms() - row.state_at <= FIX_TIMEOUT_MS {
                    return Ok(Settled::Wait);
                }
                self.ctx.cancel_run(last.id);
                self.post_failure(
                    row,
                    "the coding run took more than 6 hours, so it was stopped",
                )
                .await;
                self.fail(row, "run_failed", "the coding run ran too long")?;
                Ok(Settled::Done)
            }
            "succeeded" => Ok(Settled::Verify(Box::new(self.set_state(
                row,
                "verifying",
                GitHubRequestPatch {
                    reason: Some(String::new()),
                    ..Default::default()
                },
            )?))),
            status => {
                let why = match last.error.as_deref() {
                    Some(e) => format!("{status}: {e}"),
                    None => status.to_string(),
                };
                self.post_failure(row, &format!("the coding run {why}"))
                    .await;
                self.fail(row, "run_failed", &format!("the coding run {status}"))?;
                Ok(Settled::Done)
            }
        }
    }

    // ── Verify ──────────────────────────────────────────────────────────

    /// Run the plan's checks. The row in `pushing`, or `None` when they failed.
    async fn verify(&mut self, row: GitHubRequestRow) -> Result<Option<GitHubRequestRow>, String> {
        let Some(block) = read_plan(&row).ok().and_then(|p| checks_block(&p)) else {
            self.post_failure(&row, "the plan lost its Checks block")
                .await;
            self.fail(&row, "verify_failed", "no checks to run")?;
            return Ok(None);
        };
        let Some(host) = self.ctx.command_host() else {
            self.post_failure(&row, "this computer can't run the checks")
                .await;
            self.fail(&row, "verify_failed", "no command host")?;
            return Ok(None);
        };
        let worktree = row.worktree.clone().unwrap_or_default();
        let result = run_checks(
            host.as_ref(),
            Path::new(&worktree),
            &block,
            self.ctx.cancel.clone(),
        )
        .await;
        let tail = match result {
            Ok(ChecksResult::Passed) => {
                return Ok(Some(self.set_state(
                    &row,
                    "pushing",
                    GitHubRequestPatch {
                        reason: Some(String::new()),
                        ..Default::default()
                    },
                )?));
            }
            Ok(ChecksResult::Failed(tail)) => tail,
            Err(e) => cancelled(self.ctx, e)?,
        };
        let fence = fence_for(&tail);
        let note = format!(
            "Couldn't finish: the checks failed, so nothing was pushed.\n\n{fence}text\n{tail}\n{fence}"
        );
        self.post_note(&row, &note).await;
        self.fail(&row, "verify_failed", "the checks failed")?;
        Ok(None)
    }

    // ── Push and open ───────────────────────────────────────────────────

    /// Push, open the draft pull request when there is none, and set the
    /// comment to post.
    async fn push_and_open(
        &mut self,
        row: GitHubRequestRow,
    ) -> Result<Option<GitHubRequestRow>, String> {
        let branch = row.branch.clone().unwrap_or_default();
        let base_ref = row.base_ref.clone().unwrap_or_default();
        let pushed = match &self.worktrees {
            Some(host) => {
                host.push(
                    row.worktree.as_deref().unwrap_or_default(),
                    &branch,
                    row.issue_number,
                    &base_ref,
                    &row.repo,
                )
                .await
            }
            None => Err("this computer can't push".into()),
        };
        let subjects = match pushed {
            Ok(p) => p.commit_subjects,
            Err(e) => {
                let e = cancelled(self.ctx, e)?;
                self.post_failure(&row, &format!("the push failed: {e}"))
                    .await;
                self.fail(&row, "push_failed", &e)?;
                return Ok(None);
            }
        };
        let follow_up = base_ref == format!("origin/{branch}");
        let mut row = row;
        if row.pr_number.is_none() {
            let base = base_ref
                .strip_prefix("origin/")
                .unwrap_or(&base_ref)
                .to_string();
            let opened = async {
                let thread = self.gh.issue_thread(&row.repo, row.issue_number).await?;
                let plan = read_plan(&row)?;
                self.gh
                    .open_draft_pr(
                        &row.repo,
                        &branch,
                        &base,
                        &format!("Fix #{}: {}", row.issue_number, thread.issue.title),
                        &pr_body(&row, &plan_goal(&plan), &subjects),
                    )
                    .await
            }
            .await;
            match opened {
                Ok(pr) => {
                    row = self.patch(
                        &row,
                        GitHubRequestPatch {
                            pr_number: Some(pr.number),
                            pr_url: Some(pr.url),
                            ..Default::default()
                        },
                    )?;
                }
                Err(e) => {
                    let e = cancelled(self.ctx, e)?;
                    let compare =
                        format!("https://github.com/{}/compare/{base}...{branch}", row.repo);
                    let note = format!(
                        "Couldn't finish: pushed `{branch}` but couldn't open the pull request ({}). Compare: {compare}",
                        short_error(&e)
                    );
                    self.post_note(&row, &note).await;
                    self.fail(&row, "pr_failed", &e)?;
                    return Ok(None);
                }
            }
        }
        let url = row.pr_url.clone().unwrap_or_default();
        let n = subjects.len();
        let text = if !follow_up {
            format!("Opened {url}.")
        } else if n > 0 {
            format!(
                "Added {n} commit{} to {url}.",
                if n == 1 { "" } else { "s" }
            )
        } else {
            format!("Updated {url}.")
        };
        Ok(Some(self.set_state(
            &row,
            "posting",
            GitHubRequestPatch {
                result_text: Some(text),
                reason: Some(String::new()),
                ..Default::default()
            },
        )?))
    }

    /// Take a fix row through the stages it is ready for. The row in
    /// `posting` when it got that far; `None` when it stopped (failed, or
    /// waiting for its coding run). Any other row comes back as it is.
    pub(super) async fn run_fix_stages(
        &mut self,
        row: GitHubRequestRow,
    ) -> Result<Option<GitHubRequestRow>, String> {
        let mut next = Some(row);
        if let Some(r) = next.take_if(|r| r.state == "planning_fix") {
            next = self.plan_fix(r).await?;
        }
        if let Some(r) = next.take_if(|r| r.state == "fixing") {
            self.start_fix(&r).await?;
            return Ok(None);
        }
        if let Some(r) = next.take_if(|r| r.state == "verifying") {
            next = self.verify(r).await?;
        }
        if let Some(r) = next.take_if(|r| r.state == "pushing") {
            next = self.push_and_open(r).await?;
        }
        Ok(next)
    }

    // ── Sweep ───────────────────────────────────────────────────────────

    /// Remove the worktrees failed fixes kept for more than a week.
    pub(super) async fn sweep_kept_worktrees(&self) {
        let rows = match self.db().github_requests_list(self.job_id(), SWEEP_ROWS) {
            Ok(rows) => rows,
            Err(e) => {
                log::warn!("github_requests: worktree sweep failed: {e}");
                return;
            }
        };
        let now = now_ms();
        for row in rows {
            if row.state != "failed"
                || row.worktree.is_none()
                || now - row.updated_at < KEEP_FAILED_MS
            {
                continue;
            }
            if let Err(e) = self.drop_worktree(&row).await {
                log::warn!("github_requests: worktree sweep failed: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_needs_a_phase_heading_and_checks() {
        let good = "# Phase 01 — Fix the crash\n\n## Goal\n\nStop it.\n\n## Steps\n\n### Step 1 — Guard\n\nGuard it.\n\n## Checks\n\n```sh\ncargo test\n```\n";
        assert_eq!(plan_problem(good), None);
        assert!(plan_problem("## Goal\n\nx").unwrap().contains("Phase 01"));
        let no_checks = good.split("## Checks").next().unwrap();
        assert_eq!(
            plan_problem(no_checks),
            Some("the plan has no Checks block")
        );
    }

    #[test]
    fn the_coding_job_is_confined_to_the_plan() {
        let c = fix_job_config();
        assert_eq!(c["plan_dir"], FIX_PLAN_DIR);
        assert_eq!(c["confined"], true);
        assert_eq!(c["create_branch"], false);
        assert_eq!(c["web_research"], false);
        assert_eq!(c["write_readme"], false);
    }
}
