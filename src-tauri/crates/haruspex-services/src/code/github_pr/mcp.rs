//! The GitHub MCP server backend, for when `gh` can't be used: the catalog's
//! `github` entry (github-mcp-server v1.12.0), called directly with no
//! model, as Home's GitHub card does. Only its read-only tools.
//!
//! Its replies are REST-shaped and trimmed, so some things `gh` reads aren't
//! here: whether a check is required, the PR's GraphQL id, auto-merge and
//! merge-queue state. Lists are read as one page of 100, oldest first for
//! comments, so a PR with more than 100 comments of a kind misses its newest.
//! Checks are read whole.
//!
//! Nor does a check say which workflow it is from. When a newer check of the
//! same name would hide a failed one, their runs are asked for with
//! `actions_get`; that tool is in the server's `actions` toolset, which is off
//! by default, and without it the newest check of a name still wins.

use super::{
    cut_log, newest_checks, now_rfc3339, plain_login, run_and_job, CheckSource, CheckState,
    CommentKind, FoundCheck, FoundPr, Mergeable, PrAccess, PrCheck, PrComment, PrError, PrRef,
    PrResult, PrSnapshot, PrState, PrVia, LOG_FETCH_LINES,
};
use crate::mcp::types::McpCallOutcome;
use crate::mcp::McpSupervisor;
use crate::server_util::BoxFuture;
use crate::sidecar_util::SidecarStatus;
use serde::Deserialize;
use serde_json::{json, Value};

/// One tool call's reply text. The real one calls the app's MCP server;
/// tests replay fixtures.
pub trait McpCall: Send + Sync {
    fn call(&self, tool: String, args: Value) -> BoxFuture<PrResult<String>>;
    /// Is the server running and ready for calls?
    fn ready(&self) -> BoxFuture<bool>;
}

/// The app's GitHub MCP server, by its configured id.
pub struct SupervisorCall {
    supervisor: McpSupervisor,
    server: String,
}

impl SupervisorCall {
    pub fn new(supervisor: McpSupervisor, server: String) -> Self {
        Self { supervisor, server }
    }
}

impl McpCall for SupervisorCall {
    fn call(&self, tool: String, args: Value) -> BoxFuture<PrResult<String>> {
        let supervisor = self.supervisor.clone();
        let server = self.server.clone();
        Box::pin(async move {
            let arguments = match args {
                Value::Object(map) => Some(map),
                _ => None,
            };
            let outcome = supervisor
                .call_tool(&server, &tool, arguments, None, None, false)
                .await
                .map_err(|_| PrError::Unavailable)?;
            outcome_text(outcome)
        })
    }

    fn ready(&self) -> BoxFuture<bool> {
        let supervisor = self.supervisor.clone();
        let server = self.server.clone();
        Box::pin(async move { matches!(supervisor.status(&server).await, SidecarStatus::Ready) })
    }
}

/// A reply's text, as `outcomeText` in `src/lib/home/github.ts` reads it.
fn outcome_text(outcome: McpCallOutcome) -> PrResult<String> {
    let McpCallOutcome::Complete {
        content, is_error, ..
    } = outcome
    else {
        return Err(PrError::Github("GitHub asked for input.".into()));
    };
    let text: String = content
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .filter(|p| p.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    if is_error {
        return Err(error_for(&text));
    }
    Ok(text)
}

fn error_for(text: &str) -> PrError {
    if text.contains("404") || text.contains("Not Found") {
        return PrError::NotFound;
    }
    if text.contains("401") || text.contains("Bad credentials") {
        return PrError::Unavailable;
    }
    let line = text.lines().next().unwrap_or("").trim();
    PrError::Github(if line.is_empty() {
        "GitHub returned an error.".into()
    } else {
        line.to_string()
    })
}

async fn call_json<T: serde::de::DeserializeOwned>(
    mcp: &dyn McpCall,
    tool: &str,
    args: Value,
) -> PrResult<T> {
    let text = mcp.call(tool.to_string(), args).await?;
    serde_json::from_str(&text)
        .map_err(|e| PrError::Io(format!("Unexpected reply from the GitHub MCP server: {e}")))
}

fn split(repo: &str) -> PrResult<(&str, &str)> {
    repo.split_once('/')
        .ok_or_else(|| PrError::Io(format!("Not a repository: {repo}")))
}

// ── Calls ───────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct Me {
    login: String,
}

pub async fn access(mcp: &dyn McpCall, pr_author: Option<&str>) -> PrResult<PrAccess> {
    let me: Me = call_json(mcp, "get_me", json!({})).await?;
    let (login, _) = plain_login(&me.login);
    let can_push = pr_author.is_some_and(|a| plain_login(a).0.eq_ignore_ascii_case(&login));
    Ok(PrAccess {
        login,
        can_push,
        via: PrVia::Mcp,
    })
}

pub async fn find_for_branch(
    mcp: &dyn McpCall,
    repo: &str,
    branch: &str,
) -> PrResult<Option<FoundPr>> {
    #[derive(Deserialize)]
    struct Listed {
        number: u64,
        html_url: String,
    }
    let (owner, name) = split(repo)?;
    let found: Vec<Listed> = call_json(
        mcp,
        "list_pull_requests",
        json!({
            "owner": owner,
            "repo": name,
            "head": format!("{owner}:{branch}"),
            "state": "open",
            "fields": ["number", "html_url"],
            "perPage": 1
        }),
    )
    .await?;
    Ok(found.into_iter().next().map(|l| FoundPr {
        pr: PrRef {
            repo: repo.to_lowercase(),
            number: l.number,
        },
        url: l.html_url,
    }))
}

pub async fn failed_log(
    mcp: &dyn McpCall,
    repo: &str,
    run_id: Option<u64>,
    job_id: u64,
) -> PrResult<String> {
    #[derive(Deserialize)]
    struct Logs {
        #[serde(default)]
        logs_content: String,
    }
    let (owner, name) = split(repo)?;
    let mut args = json!({
        "owner": owner,
        "repo": name,
        "job_id": job_id,
        "return_content": true,
        "tail_lines": LOG_FETCH_LINES
    });
    if let Some(run) = run_id {
        args["run_id"] = json!(run);
    }
    let logs: Logs = call_json(mcp, "get_job_logs", args).await?;
    Ok(cut_log(&logs.logs_content))
}

// ── The snapshot ────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct Login {
    login: String,
}

#[derive(Deserialize)]
struct Ref {
    #[serde(rename = "ref")]
    name: String,
    #[serde(default)]
    sha: String,
}

#[derive(Deserialize)]
struct RestPr {
    title: String,
    state: String,
    #[serde(default)]
    merged: bool,
    mergeable_state: Option<String>,
    html_url: String,
    user: Option<Login>,
    head: Ref,
    base: Ref,
}

#[derive(Deserialize)]
struct CheckRun {
    id: u64,
    name: String,
    status: String,
    conclusion: Option<String>,
    html_url: Option<String>,
    details_url: Option<String>,
}

#[derive(Deserialize)]
struct CheckRuns {
    #[serde(default)]
    total_count: usize,
    #[serde(default)]
    check_runs: Vec<CheckRun>,
}

impl CheckRun {
    fn state(&self) -> CheckState {
        check_run_state(&self.status, self.conclusion.as_deref())
    }

    fn url(&self) -> Option<&str> {
        self.html_url.as_deref().or(self.details_url.as_deref())
    }

    /// The Actions run it is a job of.
    fn run_id(&self) -> Option<u64> {
        run_and_job(self.url()?).0
    }
}

/// `actions_get`'s `get_workflow_run`.
#[derive(Deserialize)]
struct WorkflowRun {
    id: u64,
    name: String,
    workflow_id: u64,
    #[serde(default)]
    event: String,
}

#[derive(Deserialize)]
struct Status {
    context: String,
    state: String,
    target_url: Option<String>,
}

#[derive(Deserialize)]
struct Combined {
    /// All the statuses' together, also those not listed.
    #[serde(default)]
    state: String,
    #[serde(default)]
    total_count: usize,
    #[serde(default)]
    statuses: Vec<Status>,
}

#[derive(Deserialize)]
struct RestComment {
    #[serde(default)]
    body: String,
    html_url: String,
    user: Option<Login>,
    created_at: Option<String>,
    submitted_at: Option<String>,
}

#[derive(Deserialize)]
struct ThreadComment {
    #[serde(default)]
    body: String,
    #[serde(default)]
    author: String,
    created_at: String,
    html_url: String,
}

#[derive(Deserialize)]
struct Thread {
    #[serde(default)]
    is_resolved: bool,
    #[serde(default)]
    comments: Vec<ThreadComment>,
}

#[derive(Deserialize)]
struct Threads {
    #[serde(default)]
    review_threads: Vec<Thread>,
}

/// The replies one snapshot reads, by `pull_request_read` method.
pub struct Replies {
    pub get: String,
    /// One per page.
    pub check_runs: Vec<String>,
    /// `actions_get`'s, for the runs [`runs_to_tell_apart`] names.
    pub workflow_runs: Vec<String>,
    pub status: String,
    pub comments: String,
    pub reviews: String,
    pub review_comments: String,
}

pub async fn snapshot(mcp: &dyn McpCall, pr: &PrRef) -> PrResult<PrSnapshot> {
    let (owner, name) = split(&pr.repo)?;
    let read_page = |method: &str, page: u32| {
        mcp.call(
            "pull_request_read".into(),
            json!({
                "method": method,
                "owner": owner,
                "repo": name,
                "pullNumber": pr.number,
                "perPage": 100,
                "page": page
            }),
        )
    };
    let read = |method: &str| read_page(method, 1);
    let read_check_runs = async {
        let (mut pages, mut runs) = (Vec::new(), Vec::new());
        for page in 1.. {
            let text = read_page("get_check_runs", page).await?;
            let CheckRuns {
                total_count,
                check_runs,
            } = parse(&text)?;
            let last = check_runs.is_empty();
            runs.extend(check_runs);
            pages.push(text);
            if last || runs.len() >= total_count {
                break;
            }
        }
        Ok((pages, runs))
    };
    let (get, (check_runs, runs), status, comments, reviews, review_comments) = tokio::try_join!(
        read("get"),
        read_check_runs,
        read("get_status"),
        read("get_comments"),
        read("get_reviews"),
        read("get_review_comments"),
    )?;
    let mut workflow_runs = Vec::new();
    for run in runs_to_tell_apart(&runs) {
        let args = json!({
            "method": "get_workflow_run",
            "owner": owner,
            "repo": name,
            "resource_id": run.to_string()
        });
        match mcp.call("actions_get".into(), args).await {
            Ok(text) => workflow_runs.push(text),
            Err(e) => {
                log::debug!("github pr: no workflow for run {run}: {e}");
                break;
            }
        }
    }
    parse_snapshot(
        pr,
        &Replies {
            get,
            check_runs,
            workflow_runs,
            status,
            comments,
            reviews,
            review_comments,
        },
    )
}

fn parse<T: serde::de::DeserializeOwned>(text: &str) -> PrResult<T> {
    serde_json::from_str(text)
        .map_err(|e| PrError::Io(format!("Unexpected reply from the GitHub MCP server: {e}")))
}

fn check_run_state(status: &str, conclusion: Option<&str>) -> CheckState {
    if status != "completed" {
        return CheckState::Pending;
    }
    match conclusion.unwrap_or("") {
        "success" | "neutral" | "skipped" | "stale" => CheckState::Success,
        "" => CheckState::Pending,
        _ => CheckState::Failure,
    }
}

/// The names whose newest check would hide a failed one of another run.
fn hiding_names(runs: &[CheckRun]) -> Vec<&str> {
    runs.iter()
        .filter(|old| {
            old.state() == CheckState::Failure
                && runs.iter().any(|new| {
                    new.name == old.name
                        && new.id > old.id
                        && new.run_id() != old.run_id()
                        && new.state() != CheckState::Failure
                })
        })
        .map(|c| c.name.as_str())
        .collect()
}

/// The Actions runs whose workflows say whether a newer check of the same
/// name replaces a failed one, or is another workflow's.
fn runs_to_tell_apart(runs: &[CheckRun]) -> Vec<u64> {
    let names = hiding_names(runs);
    let mut ids: Vec<u64> = runs
        .iter()
        .filter(|c| names.contains(&c.name.as_str()))
        .filter_map(CheckRun::run_id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Where `check` comes from, when all the checks of its name can be told
/// apart by `workflows`; nothing for the rest, which go by name alone.
fn source_of(check: &CheckRun, all: &[CheckRun], workflows: &[WorkflowRun]) -> CheckSource {
    let workflow = |c: &CheckRun| {
        let run = c.run_id()?;
        workflows.iter().find(|w| w.id == run)
    };
    let known = all
        .iter()
        .filter(|c| c.name == check.name)
        .all(|c| c.run_id().is_none() || workflow(c).is_some());
    match workflow(check) {
        Some(w) if known => CheckSource {
            id: format!("workflow:{}", w.workflow_id),
            event: w.event.clone(),
            label: w.name.clone(),
        },
        _ => CheckSource::default(),
    }
}

fn status_state(state: &str) -> CheckState {
    match state {
        "success" => CheckState::Success,
        "pending" => CheckState::Pending,
        _ => CheckState::Failure,
    }
}

fn rest_comment(c: RestComment, kind: CommentKind) -> PrComment {
    let (author, is_bot) = c
        .user
        .map_or_else(|| ("ghost".to_string(), false), |u| plain_login(&u.login));
    PrComment {
        id: c.html_url.clone(),
        author,
        is_bot,
        body: c.body,
        url: c.html_url,
        created_at: c.created_at.or(c.submitted_at).unwrap_or_default(),
        kind,
    }
}

pub fn parse_snapshot(pr: &PrRef, r: &Replies) -> PrResult<PrSnapshot> {
    let p: RestPr = parse(&r.get)?;
    let mut runs: Vec<CheckRun> = Vec::new();
    for page in &r.check_runs {
        runs.extend(parse::<CheckRuns>(page)?.check_runs);
    }
    let workflows: Vec<WorkflowRun> = r
        .workflow_runs
        .iter()
        .filter_map(|text| parse(text).ok())
        .collect();
    let combined: Combined = parse(&r.status)?;
    let conversation: Vec<RestComment> = parse(&r.comments)?;
    let reviews: Vec<RestComment> = parse(&r.reviews)?;
    let threads: Threads = parse(&r.review_comments)?;

    let mut checks: Vec<FoundCheck> = runs
        .iter()
        .map(|c| {
            let (run_id, job_id) = c.url().map(run_and_job).unwrap_or_default();
            FoundCheck {
                id: Some(c.id),
                source: source_of(c, &runs, &workflows),
                check: PrCheck {
                    name: c.name.clone(),
                    state: c.state(),
                    required: false,
                    run_id,
                    job_id: run_id.and(job_id),
                    url: c.url().map(str::to_string),
                },
            }
        })
        .collect();
    let status = |name: String, state: &str, url: Option<String>| FoundCheck {
        id: None,
        source: CheckSource::status(),
        check: PrCheck {
            name,
            state: status_state(state),
            required: false,
            run_id: None,
            job_id: None,
            url,
        },
    };
    // The server lists only the first statuses and can't page them, but their
    // combined state counts the rest.
    let unlisted = combined.total_count > combined.statuses.len();
    checks.extend(
        combined
            .statuses
            .into_iter()
            .map(|s| status(s.context, &s.state, s.target_url)),
    );
    if unlisted {
        checks.push(status("all commit statuses".into(), &combined.state, None));
    }

    let mut comments: Vec<PrComment> = conversation
        .into_iter()
        .map(|c| rest_comment(c, CommentKind::Conversation))
        .collect();
    comments.extend(
        reviews
            .into_iter()
            .filter(|c| !c.body.trim().is_empty())
            .map(|c| rest_comment(c, CommentKind::Review)),
    );
    comments.extend(
        threads
            .review_threads
            .into_iter()
            .filter(|t| !t.is_resolved)
            .flat_map(|t| t.comments)
            .map(|c| {
                let (author, is_bot) = plain_login(&c.author);
                PrComment {
                    id: c.html_url.clone(),
                    author,
                    is_bot,
                    body: c.body,
                    url: c.html_url,
                    created_at: c.created_at,
                    kind: CommentKind::ReviewThread,
                }
            }),
    );

    Ok(PrSnapshot {
        pr: pr.clone(),
        node_id: String::new(),
        url: p.html_url,
        title: p.title,
        state: if p.merged {
            PrState::Merged
        } else if p.state == "closed" {
            PrState::Closed
        } else {
            PrState::Open
        },
        head_branch: p.head.name,
        head_sha: p.head.sha,
        base_branch: p.base.name,
        mergeable: match p.mergeable_state.as_deref() {
            Some("dirty") => Mergeable::Conflicting,
            None | Some("unknown") => Mergeable::Unknown,
            Some(_) => Mergeable::Clean,
        },
        checks: newest_checks(checks),
        comments,
        auto_merge_enabled: false,
        is_merge_queue: false,
        merge_queue_base: false,
        author: p
            .user
            .map_or_else(|| "ghost".into(), |u| plain_login(&u.login).0),
        fetched_at: now_rfc3339(),
    })
}
