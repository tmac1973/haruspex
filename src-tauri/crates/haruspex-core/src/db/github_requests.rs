//! GitHub requests' record (`github_requests`): one row per `/haruspex`
//! trigger comment a job has seen, ignored ones included. It stops a second
//! run for one comment, holds a request's progress so a stopped run can pick
//! it up again, and feeds Home's GitHub requests card. Each job also keeps a
//! poll cursor per repo (`github_request_cursors`).

use super::*;
use rusqlite::{params, OptionalExtension};

/// The states a request moves through. The last four are finished.
const STATES: [&str; 12] = [
    "queued",
    "claiming",
    "investigating",
    "planning_fix",
    "fixing",
    "verifying",
    "pushing",
    "posting",
    "posted",
    "pr_opened",
    "failed",
    "ignored",
];
const REASONS: [&str; 16] = [
    "not_owner",
    "before_job",
    "repo_not_listed",
    "edited",
    "is_pull_request",
    "unknown_verb",
    "fix_unsupported",
    "issue_busy",
    "daily_limit",
    "claimed_elsewhere",
    "worktree_failed",
    "run_failed",
    "verify_failed",
    "push_failed",
    "pr_failed",
    "post_failed",
];
/// The states a request is no longer worked in, as a SQL list.
const FINISHED_SQL: &str = "('posted', 'pr_opened', 'failed', 'ignored')";

/// Ignored rows are kept this long.
const IGNORED_KEEP_MS: i64 = 30 * DAY_MS;
/// Posted, PR-opened and failed rows are kept this long.
const FINISHED_KEEP_MS: i64 = 180 * DAY_MS;
/// No row younger than this is pruned, so a trigger stays known well past the
/// poll window.
const MIN_KEEP_MS: i64 = 7 * DAY_MS;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct GitHubRequestRow {
    #[ts(type = "number")]
    pub id: i64,
    #[ts(type = "number")]
    pub job_id: i64,
    /// `owner/name`.
    pub repo: String,
    #[ts(type = "number")]
    pub issue_number: i64,
    /// GitHub's numeric id of the trigger comment.
    #[ts(type = "number")]
    pub comment_id: i64,
    pub comment_url: String,
    /// The word after `/haruspex`, lowercased; any word, so an unknown one
    /// can be recorded as ignored.
    pub verb: String,
    pub notes: String,
    pub state: String,
    pub reason: Option<String>,
    pub claim_nonce: Option<String>,
    #[ts(type = "number | null")]
    pub claim_comment_id: Option<i64>,
    pub post_nonce: Option<String>,
    /// The Markdown to post: the findings, or the fix's closing comment.
    pub result_text: Option<String>,
    pub result_comment_url: Option<String>,
    #[ts(type = "number | null")]
    pub pr_number: Option<i64>,
    pub pr_url: Option<String>,
    pub branch: Option<String>,
    pub base_ref: Option<String>,
    pub worktree: Option<String>,
    #[ts(type = "number | null")]
    pub run_id: Option<i64>,
    #[ts(type = "number | null")]
    pub chained_job_id: Option<i64>,
    #[ts(type = "number")]
    pub attempts: i64,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number | null")]
    pub claimed_at: Option<i64>,
    /// When `state` last changed.
    #[ts(type = "number")]
    pub state_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
}

/// A trigger seen for the first time.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct NewGitHubRequest {
    #[ts(type = "number")]
    pub job_id: i64,
    pub repo: String,
    #[ts(type = "number")]
    pub issue_number: i64,
    #[ts(type = "number")]
    pub comment_id: i64,
    pub comment_url: String,
    pub verb: String,
    #[serde(default)]
    pub notes: String,
    pub state: String,
    #[serde(default)]
    #[ts(optional)]
    pub reason: Option<String>,
    #[serde(default)]
    #[ts(optional, type = "number")]
    pub run_id: Option<i64>,
}

/// A change to a row. A field left out stays as it is; `""` clears a text
/// field. `updated_at` is always set to now, and `state_at` too when the
/// state changes.
#[derive(Clone, Debug, Default, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct GitHubRequestPatch {
    #[serde(default)]
    #[ts(optional)]
    pub state: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub reason: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub claim_nonce: Option<String>,
    #[serde(default)]
    #[ts(optional, type = "number")]
    pub claim_comment_id: Option<i64>,
    #[serde(default)]
    #[ts(optional)]
    pub post_nonce: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub result_text: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub result_comment_url: Option<String>,
    #[serde(default)]
    #[ts(optional, type = "number")]
    pub pr_number: Option<i64>,
    #[serde(default)]
    #[ts(optional)]
    pub pr_url: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub branch: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub base_ref: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub worktree: Option<String>,
    #[serde(default)]
    #[ts(optional, type = "number")]
    pub run_id: Option<i64>,
    #[serde(default)]
    #[ts(optional, type = "number")]
    pub chained_job_id: Option<i64>,
    #[serde(default)]
    #[ts(optional, type = "number")]
    pub attempts: Option<i64>,
    #[serde(default)]
    #[ts(optional, type = "number")]
    pub claimed_at: Option<i64>,
}

/// What a prune deleted that lives outside the table: the fix jobs it chained
/// and the worktrees it kept, for the caller to remove.
#[derive(Clone, Debug, Default, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct GitHubRequestPruned {
    #[ts(type = "number[]")]
    pub chained_job_ids: Vec<i64>,
    pub worktrees: Vec<String>,
}

const COLS: &str = "id, job_id, repo, issue_number, comment_id, comment_url, verb, notes, state,
     reason, claim_nonce, claim_comment_id, post_nonce, result_text, result_comment_url,
     pr_number, pr_url, branch, base_ref, worktree, run_id, chained_job_id, attempts,
     created_at, claimed_at, state_at, updated_at";

fn row_of(row: &rusqlite::Row) -> rusqlite::Result<GitHubRequestRow> {
    Ok(GitHubRequestRow {
        id: row.get(0)?,
        job_id: row.get(1)?,
        repo: row.get(2)?,
        issue_number: row.get(3)?,
        comment_id: row.get(4)?,
        comment_url: row.get(5)?,
        verb: row.get(6)?,
        notes: row.get(7)?,
        state: row.get(8)?,
        reason: row.get(9)?,
        claim_nonce: row.get(10)?,
        claim_comment_id: row.get(11)?,
        post_nonce: row.get(12)?,
        result_text: row.get(13)?,
        result_comment_url: row.get(14)?,
        pr_number: row.get(15)?,
        pr_url: row.get(16)?,
        branch: row.get(17)?,
        base_ref: row.get(18)?,
        worktree: row.get(19)?,
        run_id: row.get(20)?,
        chained_job_id: row.get(21)?,
        attempts: row.get(22)?,
        created_at: row.get(23)?,
        claimed_at: row.get(24)?,
        state_at: row.get(25)?,
        updated_at: row.get(26)?,
    })
}

fn check_one(value: &str, allowed: &[&str], what: &str) -> Result<(), String> {
    if allowed.contains(&value) {
        Ok(())
    } else {
        Err(format!("{value:?} is not a GitHub request {what}"))
    }
}

/// SQL that sets a nullable text column from a patch field: a NULL argument
/// keeps it, `''` clears it.
fn text_set(col: &str, arg: usize) -> String {
    format!("{col} = CASE WHEN ?{arg} = '' THEN NULL ELSE COALESCE(?{arg}, {col}) END")
}

impl Database {
    pub fn github_request_get(&self, id: i64) -> Result<Option<GitHubRequestRow>, String> {
        self.conn()
            .query_row(
                &format!("SELECT {COLS} FROM github_requests WHERE id = ?1"),
                params![id],
                row_of,
            )
            .optional()
            .map_err(|e| format!("GitHub request read failed: {e}"))
    }

    /// Record a trigger. Returns the new row's id, or None when the job
    /// already has that comment.
    pub fn github_request_insert(&self, new: &NewGitHubRequest) -> Result<Option<i64>, String> {
        check_one(&new.state, &STATES, "state")?;
        let reason = new.reason.as_deref().filter(|r| !r.is_empty());
        if let Some(r) = reason {
            check_one(r, &REASONS, "reason")?;
        }
        let now = chrono_now();
        let conn = self.conn();
        let n = conn
            .execute(
                "INSERT OR IGNORE INTO github_requests
                     (job_id, repo, issue_number, comment_id, comment_url, verb, notes, state,
                      reason, run_id, created_at, state_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11, ?11)",
                params![
                    new.job_id,
                    new.repo,
                    new.issue_number,
                    new.comment_id,
                    new.comment_url,
                    new.verb,
                    new.notes,
                    new.state,
                    reason,
                    new.run_id,
                    now
                ],
            )
            .map_err(|e| format!("GitHub request insert failed: {e}"))?;
        Ok((n > 0).then(|| conn.last_insert_rowid()))
    }

    /// Change the fields the patch gives.
    pub fn github_request_update(&self, id: i64, patch: &GitHubRequestPatch) -> Result<(), String> {
        if let Some(s) = &patch.state {
            check_one(s, &STATES, "state")?;
        }
        if let Some(r) = patch.reason.as_deref().filter(|r| !r.is_empty()) {
            check_one(r, &REASONS, "reason")?;
        }
        let sql = format!(
            "UPDATE github_requests SET
                 state_at = CASE WHEN ?2 IS NOT NULL AND ?2 IS NOT state THEN ?18
                                 ELSE state_at END,
                 state = COALESCE(?2, state),
                 {}, {}, claim_comment_id = COALESCE(?5, claim_comment_id),
                 {}, {}, {}, pr_number = COALESCE(?9, pr_number),
                 {}, {}, {}, {},
                 run_id = COALESCE(?14, run_id),
                 chained_job_id = COALESCE(?15, chained_job_id),
                 attempts = COALESCE(?16, attempts),
                 claimed_at = COALESCE(?17, claimed_at),
                 updated_at = ?18
             WHERE id = ?1",
            text_set("reason", 3),
            text_set("claim_nonce", 4),
            text_set("post_nonce", 6),
            text_set("result_text", 7),
            text_set("result_comment_url", 8),
            text_set("pr_url", 10),
            text_set("branch", 11),
            text_set("base_ref", 12),
            text_set("worktree", 13),
        );
        self.conn()
            .execute(
                &sql,
                params![
                    id,
                    patch.state,
                    patch.reason,
                    patch.claim_nonce,
                    patch.claim_comment_id,
                    patch.post_nonce,
                    patch.result_text,
                    patch.result_comment_url,
                    patch.pr_number,
                    patch.pr_url,
                    patch.branch,
                    patch.base_ref,
                    patch.worktree,
                    patch.run_id,
                    patch.chained_job_id,
                    patch.attempts,
                    patch.claimed_at,
                    chrono_now()
                ],
            )
            .map_err(|e| format!("GitHub request update failed: {e}"))?;
        Ok(())
    }

    fn github_requests_where(
        &self,
        clause: &str,
        args: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<GitHubRequestRow>, String> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {COLS} FROM github_requests WHERE {clause}"
            ))
            .map_err(|e| format!("GitHub requests query failed: {e}"))?;
        let rows = stmt
            .query_map(args, row_of)
            .map_err(|e| format!("GitHub requests query failed: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("GitHub request row read failed: {e}"))
    }

    /// The job's latest rows, newest first.
    pub fn github_requests_list(
        &self,
        job_id: i64,
        limit: i64,
    ) -> Result<Vec<GitHubRequestRow>, String> {
        self.github_requests_where(
            "job_id = ?1 ORDER BY created_at DESC, id DESC LIMIT ?2",
            &[&job_id, &limit.clamp(1, 500)],
        )
    }

    /// The job's unfinished rows (queued ones included), oldest first.
    pub fn github_requests_open(&self, job_id: i64) -> Result<Vec<GitHubRequestRow>, String> {
        self.github_requests_where(
            &format!("job_id = ?1 AND state NOT IN {FINISHED_SQL} ORDER BY created_at, id"),
            &[&job_id],
        )
    }

    /// Every row of one issue, oldest first.
    pub fn github_requests_issue(
        &self,
        job_id: i64,
        repo: &str,
        issue_number: i64,
    ) -> Result<Vec<GitHubRequestRow>, String> {
        self.github_requests_where(
            "job_id = ?1 AND repo = ?2 AND issue_number = ?3 ORDER BY created_at, id",
            &[&job_id, &repo, &issue_number],
        )
    }

    /// The job's row for one trigger comment, if it has seen it.
    pub fn github_request_by_comment(
        &self,
        job_id: i64,
        comment_id: i64,
    ) -> Result<Option<GitHubRequestRow>, String> {
        Ok(self
            .github_requests_where(
                "job_id = ?1 AND comment_id = ?2 LIMIT 1",
                &[&job_id, &comment_id],
            )?
            .into_iter()
            .next())
    }

    /// How many of the job's triggers since `since_ms` it acted on. Queued
    /// rows count, so one poll that finds several can't pass the limit;
    /// ignored ones (another computer's claims included) don't.
    pub fn github_requests_count_since(&self, job_id: i64, since_ms: i64) -> Result<i64, String> {
        self.conn()
            .query_row(
                "SELECT count(*) FROM github_requests
                 WHERE job_id = ?1 AND created_at >= ?2 AND state != 'ignored'",
                params![job_id, since_ms],
                |r| r.get(0),
            )
            .map_err(|e| format!("GitHub request count failed: {e}"))
    }

    /// Whether the job is still working on a request for this issue.
    pub fn github_requests_active_for_issue(
        &self,
        job_id: i64,
        repo: &str,
        issue_number: i64,
    ) -> Result<bool, String> {
        self.conn()
            .query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM github_requests
                     WHERE job_id = ?1 AND repo = ?2 AND issue_number = ?3
                     AND state NOT IN {FINISHED_SQL})"
                ),
                params![job_id, repo, issue_number],
                |r| r.get(0),
            )
            .map_err(|e| format!("GitHub request read failed: {e}"))
    }

    /// Drop the job's old finished rows. Returns their chained jobs and kept
    /// worktrees.
    pub fn github_requests_prune(&self, job_id: i64) -> Result<GitHubRequestPruned, String> {
        self.github_requests_prune_at(job_id, chrono_now())
    }

    pub(super) fn github_requests_prune_at(
        &self,
        job_id: i64,
        now: i64,
    ) -> Result<GitHubRequestPruned, String> {
        let clause = "job_id = ?1 AND updated_at < ?2 AND (
                 (state = 'ignored' AND updated_at < ?3)
                 OR (state IN ('posted', 'pr_opened', 'failed') AND updated_at < ?4)
             )";
        let args = params![
            job_id,
            now - MIN_KEEP_MS,
            now - IGNORED_KEEP_MS,
            now - FINISHED_KEEP_MS
        ];
        let mut conn = self.conn();
        let tx = conn
            .transaction()
            .map_err(|e| format!("GitHub request prune failed: {e}"))?;
        let mut pruned = GitHubRequestPruned::default();
        {
            let mut stmt = tx
                .prepare(&format!(
                    "SELECT chained_job_id, worktree FROM github_requests WHERE {clause} ORDER BY id"
                ))
                .map_err(|e| format!("GitHub request prune failed: {e}"))?;
            let rows = stmt
                .query_map(args, |r| {
                    Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<String>>(1)?))
                })
                .map_err(|e| format!("GitHub request prune failed: {e}"))?;
            for row in rows {
                let (job, worktree) =
                    row.map_err(|e| format!("GitHub request prune failed: {e}"))?;
                pruned.chained_job_ids.extend(job);
                pruned.worktrees.extend(worktree.filter(|w| !w.is_empty()));
            }
        }
        tx.execute(&format!("DELETE FROM github_requests WHERE {clause}"), args)
            .map_err(|e| format!("GitHub request prune failed: {e}"))?;
        tx.commit()
            .map_err(|e| format!("GitHub request prune failed: {e}"))?;
        Ok(pruned)
    }

    /// When the job last finished a clean poll of this repo (ms), if ever.
    pub fn github_request_cursor_get(
        &self,
        job_id: i64,
        repo: &str,
    ) -> Result<Option<i64>, String> {
        self.conn()
            .query_row(
                "SELECT polled_at FROM github_request_cursors WHERE job_id = ?1 AND repo = ?2",
                params![job_id, repo],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("GitHub request cursor read failed: {e}"))
    }

    pub fn github_request_cursor_set(
        &self,
        job_id: i64,
        repo: &str,
        polled_at: i64,
    ) -> Result<(), String> {
        self.conn()
            .execute(
                "INSERT INTO github_request_cursors (job_id, repo, polled_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(job_id, repo) DO UPDATE SET polled_at = excluded.polled_at",
                params![job_id, repo, polled_at],
            )
            .map_err(|e| format!("GitHub request cursor write failed: {e}"))?;
        Ok(())
    }
}
