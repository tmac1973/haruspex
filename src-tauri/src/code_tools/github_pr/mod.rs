//! A Code session's pull request on github.com: what its checks, conflicts
//! and comments say, and GitHub's auto-merge. The PR watcher (#1391) is
//! built on this.
//!
//! Two backends answer the same questions. The user's own `gh` comes first,
//! run where the session's git runs (the host, or inside its WSL distro), so
//! it is the account the agent pushes with. When `gh` is missing or signed
//! out, the GitHub MCP server from the catalog stands in. That path only
//! reads: GitHub's auto-merge has no MCP tool, so it needs `gh`.
//!
//! Callers get a [`PrApi`] from the [`PrApiFactory`] for one session's place,
//! pick a backend once with [`PrApi::via`], store it, and pass it to every
//! later call. A PR stays on one backend until that backend reports
//! [`PrError::SignedOut`] or [`PrError::Unavailable`]; then the caller asks
//! [`PrApi::via`] again.

pub mod autofix;
pub mod commands;
mod gh;
mod mcp;
pub mod watch;

use super::git::Place;
use crate::server_util::BoxFuture;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub use gh::GhRunner;
pub use mcp::McpCall;

/// The most of a failed job's log a caller gets: its last lines, then its
/// last bytes, so the model sees where it broke.
pub const LOG_LINES: usize = 200;
pub const LOG_BYTES: usize = 8 * 1024;
/// How much of a job's log to ask the GitHub MCP server for: enough to reach
/// the failures above a long run's tail, which [`cut_log`] then picks out.
pub const LOG_FETCH_LINES: usize = 5_000;
/// The tail kept beside the failures picked out of a long log.
const FAIL_TAIL_LINES: usize = 40;
/// Lines kept around each failure line: the test's name above, the
/// assertion and its diff below.
const FAIL_BEFORE: usize = 2;
const FAIL_AFTER: usize = 15;

// ── Types ───────────────────────────────────────────────────────────────

/// One pull request: `owner/name` (lowercase) and its number.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct PrRef {
    pub repo: String,
    #[ts(type = "number")]
    pub number: u64,
}

/// Which backend answers for a PR.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "lowercase")]
pub enum PrVia {
    Gh,
    Mcp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "lowercase")]
pub enum PrState {
    Open,
    Merged,
    Closed,
}

/// A check's outcome, folded to what the watcher acts on. Skipped, neutral
/// and stale checks count as passed: none of them blocks a merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "lowercase")]
pub enum CheckState {
    Pending,
    Success,
    Failure,
}

/// Whether the PR merges into its base without conflicts. `Clean` means
/// only that: checks or reviews may still block it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "lowercase")]
pub enum Mergeable {
    Clean,
    Conflicting,
    Unknown,
}

/// One check on the PR's head commit: a CI job (check run) or a commit
/// status. The newest run of each name only: a re-run replaces the old one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct PrCheck {
    pub name: String,
    pub state: CheckState,
    /// A required check of the base branch. Always false over MCP, whose
    /// replies don't say.
    pub required: bool,
    /// The Actions run and job, for its log. None for a commit status or a
    /// check from another app.
    #[ts(type = "number | null")]
    pub run_id: Option<u64>,
    #[ts(type = "number | null")]
    pub job_id: Option<u64>,
    pub url: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum CommentKind {
    /// On the PR's conversation.
    Conversation,
    /// A review's own text.
    Review,
    /// On a line of the diff, in an unresolved thread.
    ReviewThread,
}

/// A comment someone left on the PR.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct PrComment {
    /// Its URL, which both backends give and which never changes; the two
    /// backends' own ids differ.
    pub id: String,
    /// The login, without the `[bot]` some replies add.
    pub author: String,
    pub is_bot: bool,
    pub body: String,
    pub url: String,
    pub created_at: String,
    pub kind: CommentKind,
}

/// What a PR looks like now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct PrSnapshot {
    pub pr: PrRef,
    /// GitHub's GraphQL id, for taking the PR out of a merge queue. Empty
    /// over MCP.
    pub node_id: String,
    pub url: String,
    pub title: String,
    pub state: PrState,
    pub head_branch: String,
    pub head_sha: String,
    pub base_branch: String,
    pub mergeable: Mergeable,
    pub checks: Vec<PrCheck>,
    pub comments: Vec<PrComment>,
    /// GitHub's auto-merge is on. Always false over MCP.
    pub auto_merge_enabled: bool,
    /// The PR is in its base branch's merge queue now.
    pub is_merge_queue: bool,
    /// Its base branch merges through a queue, so merging it queues it.
    /// Always false over MCP.
    pub merge_queue_base: bool,
    pub author: String,
    /// When this was read (RFC 3339, UTC).
    pub fetched_at: String,
}

/// Who the backend is signed in as, and whether that account may push to
/// the PR's branch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct PrAccess {
    pub login: String,
    pub can_push: bool,
    pub via: PrVia,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "lowercase")]
pub enum MergeMethod {
    Squash,
    Merge,
    Rebase,
}

/// Which merge methods a repository allows: squash, merge commit, rebase.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AllowedMethods {
    pub squash: bool,
    pub merge: bool,
    pub rebase: bool,
}

/// An open PR found for a branch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct FoundPr {
    pub pr: PrRef,
    pub url: String,
}

/// Why a PR call failed. `Display` is one sentence for the UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrError {
    /// `gh` is installed but not signed in.
    SignedOut,
    /// Neither backend can be used: no `gh`, and the GitHub MCP server isn't
    /// set up or running.
    Unavailable,
    /// The operation needs `gh`; the MCP server can't do it.
    NeedsGh,
    NotFound,
    WrongRepo,
    /// GitHub refused, in its own words.
    Github(String),
    /// The program couldn't be run, timed out, or answered with something
    /// that isn't what GitHub sends.
    Io(String),
}

impl std::fmt::Display for PrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PrError::SignedOut => f.write_str("gh isn't signed in to github.com."),
            PrError::Unavailable => f.write_str(
                "Can't reach GitHub: sign in to gh, or start GitHub in Settings → MCP servers.",
            ),
            PrError::NeedsGh => f.write_str("This needs gh signed in."),
            PrError::NotFound => f.write_str("GitHub has no such pull request."),
            PrError::WrongRepo => f.write_str("That PR is in another repository."),
            PrError::Github(m) | PrError::Io(m) => f.write_str(m),
        }
    }
}

impl From<PrError> for String {
    fn from(e: PrError) -> Self {
        e.to_string()
    }
}

pub type PrResult<T> = Result<T, PrError>;

// ── The API ─────────────────────────────────────────────────────────────

/// Every PR question, for one place. Boxed futures, as `server_util` does:
/// the crate has no async-trait.
pub trait PrApi: Send + Sync {
    /// The backend to use for `repo`: `gh` when it is installed and signed
    /// in, else the MCP server when it is running, else
    /// [`PrError::Unavailable`].
    fn via(&self, repo: String) -> BoxFuture<PrResult<PrVia>>;
    /// The signed-in account and its push access. Over MCP there is no
    /// permission to read, so it may push only when it wrote the PR:
    /// `pr_author` is compared with its login (no author, no push).
    fn access(
        &self,
        via: PrVia,
        repo: String,
        pr_author: Option<String>,
    ) -> BoxFuture<PrResult<PrAccess>>;
    /// The open PR whose head is `branch` in `repo` itself, if any.
    fn find_for_branch(
        &self,
        via: PrVia,
        repo: String,
        branch: String,
    ) -> BoxFuture<PrResult<Option<FoundPr>>>;
    fn snapshot(&self, via: PrVia, pr: PrRef) -> BoxFuture<PrResult<PrSnapshot>>;
    /// A failed job's log, cut with [`cut_log`].
    fn failed_log(
        &self,
        via: PrVia,
        repo: String,
        run_id: Option<u64>,
        job_id: u64,
    ) -> BoxFuture<PrResult<String>>;
    /// Turn GitHub's auto-merge on or off, from a snapshot read just before:
    /// on a queue base, on queues the PR, and off takes a queued PR out.
    fn set_auto_merge(&self, via: PrVia, snap: PrSnapshot, on: bool) -> BoxFuture<PrResult<()>>;
}

/// Where a session's PR calls go: its git's place, and the GitHub MCP
/// server the frontend set up (its id), if any.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrTarget {
    pub place: Place,
    pub mcp_server: Option<String>,
}

/// Makes the [`PrApi`] for a session. Managed as Tauri state, so commands
/// and the watcher share one, and tests swap in a fake.
pub type PrApiFactory = Arc<dyn Fn(PrTarget) -> Arc<dyn PrApi> + Send + Sync>;

/// The real factory: `gh` at the target's place, and the app's MCP
/// supervisor.
pub fn pr_api_factory(app: tauri::AppHandle) -> PrApiFactory {
    Arc::new(move |target: PrTarget| {
        let mcp = target
            .mcp_server
            .map(|id| Arc::new(mcp::SupervisorCall::new(app.clone(), id)) as Arc<dyn McpCall>);
        let gh = Arc::new(gh::PlaceRunner::new(target.place)) as Arc<dyn GhRunner>;
        Arc::new(PrClient::new(gh, mcp)) as Arc<dyn PrApi>
    })
}

/// The real [`PrApi`]: `gh` first, MCP second.
pub struct PrClient {
    gh: Arc<dyn GhRunner>,
    mcp: Option<Arc<dyn McpCall>>,
}

impl PrClient {
    pub fn new(gh: Arc<dyn GhRunner>, mcp: Option<Arc<dyn McpCall>>) -> Self {
        Self { gh, mcp }
    }

    fn mcp(&self) -> PrResult<Arc<dyn McpCall>> {
        self.mcp.clone().ok_or(PrError::Unavailable)
    }
}

impl PrApi for PrClient {
    fn via(&self, repo: String) -> BoxFuture<PrResult<PrVia>> {
        let gh = self.gh.clone();
        let mcp = self.mcp.clone();
        Box::pin(async move {
            if gh.available().await && gh::access(&*gh, &repo).await.is_ok() {
                return Ok(PrVia::Gh);
            }
            match mcp {
                Some(m) if m.ready().await => Ok(PrVia::Mcp),
                _ => Err(PrError::Unavailable),
            }
        })
    }

    fn access(
        &self,
        via: PrVia,
        repo: String,
        pr_author: Option<String>,
    ) -> BoxFuture<PrResult<PrAccess>> {
        let gh = self.gh.clone();
        let mcp = self.mcp();
        Box::pin(async move {
            match via {
                PrVia::Gh => gh::access(&*gh, &repo).await,
                PrVia::Mcp => mcp::access(&*mcp?, pr_author.as_deref()).await,
            }
        })
    }

    fn find_for_branch(
        &self,
        via: PrVia,
        repo: String,
        branch: String,
    ) -> BoxFuture<PrResult<Option<FoundPr>>> {
        let gh = self.gh.clone();
        let mcp = self.mcp();
        Box::pin(async move {
            match via {
                PrVia::Gh => gh::find_for_branch(&*gh, &repo, &branch).await,
                PrVia::Mcp => mcp::find_for_branch(&*mcp?, &repo, &branch).await,
            }
        })
    }

    fn snapshot(&self, via: PrVia, pr: PrRef) -> BoxFuture<PrResult<PrSnapshot>> {
        let gh = self.gh.clone();
        let mcp = self.mcp();
        Box::pin(async move {
            match via {
                PrVia::Gh => gh::snapshot(&*gh, &pr).await,
                PrVia::Mcp => mcp::snapshot(&*mcp?, &pr).await,
            }
        })
    }

    fn failed_log(
        &self,
        via: PrVia,
        repo: String,
        run_id: Option<u64>,
        job_id: u64,
    ) -> BoxFuture<PrResult<String>> {
        let gh = self.gh.clone();
        let mcp = self.mcp();
        Box::pin(async move {
            match via {
                PrVia::Gh => gh::failed_log(&*gh, &repo, job_id).await,
                PrVia::Mcp => mcp::failed_log(&*mcp?, &repo, run_id, job_id).await,
            }
        })
    }

    fn set_auto_merge(&self, via: PrVia, snap: PrSnapshot, on: bool) -> BoxFuture<PrResult<()>> {
        let gh = self.gh.clone();
        Box::pin(async move {
            match via {
                PrVia::Gh => gh::set_auto_merge(&*gh, &snap, on).await,
                PrVia::Mcp => Err(PrError::NeedsGh),
            }
        })
    }
}

// ── Helpers ─────────────────────────────────────────────────────────────

/// The method auto-merge uses: squash, else a merge commit, else rebase.
pub fn choose_method(allowed: AllowedMethods) -> Option<MergeMethod> {
    if allowed.squash {
        Some(MergeMethod::Squash)
    } else if allowed.merge {
        Some(MergeMethod::Merge)
    } else if allowed.rebase {
        Some(MergeMethod::Rebase)
    } else {
        None
    }
}

/// `https://github.com/o/n/pull/N`, with anything after the number (a tab
/// such as `/files`, a query, a fragment). Nothing else: no other host, no
/// issue URL.
pub fn parse_pr_url(url: &str) -> Option<PrRef> {
    let rest = url.trim().strip_prefix("https://github.com/")?;
    let mut parts = rest.splitn(4, '/');
    let owner = parts.next()?;
    let name = parts.next()?;
    if parts.next()? != "pull" {
        return None;
    }
    let tail = parts.next()?;
    let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
    let after = &tail[digits.len()..];
    if digits.is_empty() || !(after.is_empty() || after.starts_with(['/', '?', '#'])) {
        return None;
    }
    let ok = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    if !ok(owner) || !ok(name) {
        return None;
    }
    Some(PrRef {
        repo: format!("{owner}/{name}").to_lowercase(),
        number: digits.parse().ok()?,
    })
}

/// A failed job's log, cut to [`LOG_BYTES`]. A short log comes whole. A
/// long one keeps the lines that say what failed, from wherever they are,
/// then its end: a test runner prints each failure where it happens and only
/// a count at the end, so the end alone showed an Auto-fix turn a page of
/// passing tests and "# fail 4" (#1453). With no failure lines to find, the
/// last [`LOG_LINES`] lines and then the last bytes, as before.
pub fn cut_log(log: &str) -> String {
    let lines: Vec<&str> = log.trim_end().lines().collect();
    let tail_start = lines.len().saturating_sub(FAIL_TAIL_LINES);
    let failures = failure_blocks(&lines[..tail_start]);
    if failures.is_empty() || lines.join("\n").len() <= LOG_BYTES {
        return last_of(&lines, LOG_LINES, LOG_BYTES);
    }
    let tail = last_of(&lines[tail_start..], FAIL_TAIL_LINES, LOG_BYTES / 3);
    let mut room = LOG_BYTES.saturating_sub(tail.len());
    let mut out: Vec<String> = Vec::new();
    let mut next = 0;
    for (from, to) in failures {
        let block = lines[from..to].join("\n");
        let gap = gap_note(from - next);
        if block.len() + gap.len() + 1 > room {
            break;
        }
        room -= block.len() + gap.len() + 1;
        if !gap.is_empty() {
            out.push(gap);
        }
        out.push(block);
        next = to;
    }
    if out.is_empty() {
        return last_of(&lines, LOG_LINES, LOG_BYTES);
    }
    let gap = gap_note(tail_start - next);
    if !gap.is_empty() {
        out.push(gap);
    }
    out.push(tail);
    out.join("\n")
}

/// The last `max_lines` of `lines`, then their last `max_bytes` bytes (on a
/// character boundary).
fn last_of(lines: &[&str], max_lines: usize, max_bytes: usize) -> String {
    let start = lines.len().saturating_sub(max_lines);
    let tail = lines[start..].join("\n");
    if tail.len() <= max_bytes {
        return tail;
    }
    let mut from = tail.len() - max_bytes;
    while !tail.is_char_boundary(from) {
        from += 1;
    }
    tail[from..].to_string()
}

fn gap_note(skipped: usize) -> String {
    match skipped {
        0 => String::new(),
        1 => "[… 1 line left out …]".into(),
        n => format!("[… {n} lines left out …]"),
    }
}

/// Whether a log line reports a failure, in the words the common test
/// runners and compilers use. A false hit costs only room.
fn is_failure_line(line: &str) -> bool {
    const MARKS: &[&str] = &[
        "not ok ",
        "✖",
        "✗",
        "×",
        "FAIL ",
        "FAILED",
        "--- FAIL",
        "error:",
        "error[",
        "Error:",
        "AssertionError",
        "panicked at",
        "Traceback (most recent call last)",
        "##[error]",
    ];
    MARKS.iter().any(|m| line.contains(m))
}

/// The ranges (`from..to`) around each failure line in `lines`, merged where
/// they touch, in order.
fn failure_blocks(lines: &[&str]) -> Vec<(usize, usize)> {
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if !is_failure_line(line) {
            continue;
        }
        let from = i.saturating_sub(FAIL_BEFORE);
        let to = (i + FAIL_AFTER + 1).min(lines.len());
        match blocks.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => blocks.push((from, to)),
        }
    }
    blocks
}

/// One check per name, the newest: the highest id wins, and among checks
/// without one (commit statuses) the last. Keeps first-seen order.
pub(crate) fn newest_per_name(checks: Vec<(Option<u64>, PrCheck)>) -> Vec<PrCheck> {
    let mut out: Vec<(Option<u64>, PrCheck)> = Vec::new();
    for (id, check) in checks {
        match out.iter_mut().find(|(_, c)| c.name == check.name) {
            Some(slot) => {
                let newer = match (slot.0, id) {
                    (Some(old), Some(new)) => new > old,
                    _ => true,
                };
                if newer {
                    *slot = (id, check);
                }
            }
            None => out.push((id, check)),
        }
    }
    out.into_iter().map(|(_, c)| c).collect()
}

/// The run and job ids in an Actions job URL
/// (`…/actions/runs/<run>/job/<job>`).
pub(crate) fn run_and_job(url: &str) -> (Option<u64>, Option<u64>) {
    let after = |key: &str| {
        url.split_once(key)
            .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
            .and_then(|s| s.parse().ok())
    };
    (after("/actions/runs/"), after("/job/"))
}

/// A login as GraphQL spells it: REST adds `[bot]` to an app's.
pub(crate) fn plain_login(login: &str) -> (String, bool) {
    match login.strip_suffix("[bot]") {
        Some(bare) => (bare.to_string(), true),
        None => (login.to_string(), false),
    }
}

pub(crate) fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[cfg(test)]
pub(crate) mod tests;
