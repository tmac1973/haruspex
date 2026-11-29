//! The GitHub MCP server backend, for when `gh` can't be used: the catalog's
//! `github` entry (github-mcp-server v1.12.0), called directly with no
//! model, as Home's GitHub card does. Only its read-only tools.
//!
//! Its replies are REST-shaped and trimmed, so some things `gh` reads aren't
//! here: whether a check is required, the PR's GraphQL id, auto-merge and
//! merge-queue state. Lists are read as one page of 100, oldest first for
//! comments, so a PR with more than 100 comments of a kind misses its newest.

use super::{
    cut_log, newest_per_name, now_rfc3339, plain_login, run_and_job, CheckState, CommentKind,
    FoundPr, Mergeable, PrAccess, PrCheck, PrComment, PrError, PrRef, PrResult, PrSnapshot,
    PrState, PrVia, LOG_FETCH_LINES,
};
use crate::integrations::mcp::types::McpCallOutcome;
use crate::integrations::mcp::McpSupervisor;
use crate::server_util::BoxFuture;
use crate::sidecar_util::SidecarStatus;
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::Manager;

/// One tool call's reply text. The real one calls the app's MCP server;
/// tests replay fixtures.
pub trait McpCall: Send + Sync {
    fn call(&self, tool: String, args: Value) -> BoxFuture<PrResult<String>>;
    /// Is the server running and ready for calls?
    fn ready(&self) -> BoxFuture<bool>;
}

/// The app's GitHub MCP server, by its configured id.
pub(super) struct SupervisorCall {
    app: tauri::AppHandle,
    server: String,
}

impl SupervisorCall {
    pub(super) fn new(app: tauri::AppHandle, server: String) -> Self {
        Self { app, server }
    }
}

impl McpCall for SupervisorCall {
    fn call(&self, tool: String, args: Value) -> BoxFuture<PrResult<String>> {
        let app = self.app.clone();
        let server = self.server.clone();
        Box::pin(async move {
            let arguments = match args {
                Value::Object(map) => Some(map),
                _ => None,
            };
            let supervisor = app.state::<McpSupervisor>();
            let outcome = supervisor
                .call_tool(&server, &tool, arguments, None, None)
                .await
                .map_err(|_| PrError::Unavailable)?;
            outcome_text(outcome)
        })
    }

    fn ready(&self) -> BoxFuture<bool> {
        let app = self.app.clone();
        let server = self.server.clone();
        Box::pin(async move {
            matches!(
                app.state::<McpSupervisor>().status(&server).await,
                SidecarStatus::Ready
            )
        })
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

pub(super) async fn access(mcp: &dyn McpCall, pr_author: Option<&str>) -> PrResult<PrAccess> {
    let me: Me = call_json(mcp, "get_me", json!({})).await?;
    let (login, _) = plain_login(&me.login);
    let can_push = pr_author.is_some_and(|a| plain_login(a).0.eq_ignore_ascii_case(&login));
    Ok(PrAccess {
        login,
        can_push,
        via: PrVia::Mcp,
    })
}

pub(super) async fn find_for_branch(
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

pub(super) async fn failed_log(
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
    check_runs: Vec<CheckRun>,
}

#[derive(Deserialize)]
struct Status {
    context: String,
    state: String,
    target_url: Option<String>,
}

#[derive(Deserialize)]
struct Combined {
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
pub(super) struct Replies {
    pub get: String,
    pub check_runs: String,
    pub status: String,
    pub comments: String,
    pub reviews: String,
    pub review_comments: String,
}

pub(super) async fn snapshot(mcp: &dyn McpCall, pr: &PrRef) -> PrResult<PrSnapshot> {
    let (owner, name) = split(&pr.repo)?;
    let read = |method: &str| {
        mcp.call(
            "pull_request_read".into(),
            json!({
                "method": method,
                "owner": owner,
                "repo": name,
                "pullNumber": pr.number,
                "perPage": 100
            }),
        )
    };
    let (get, check_runs, status, comments, reviews, review_comments) = tokio::try_join!(
        read("get"),
        read("get_check_runs"),
        read("get_status"),
        read("get_comments"),
        read("get_reviews"),
        read("get_review_comments"),
    )?;
    parse_snapshot(
        pr,
        &Replies {
            get,
            check_runs,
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

pub(super) fn parse_snapshot(pr: &PrRef, r: &Replies) -> PrResult<PrSnapshot> {
    let p: RestPr = parse(&r.get)?;
    let runs: CheckRuns = parse(&r.check_runs)?;
    let combined: Combined = parse(&r.status)?;
    let conversation: Vec<RestComment> = parse(&r.comments)?;
    let reviews: Vec<RestComment> = parse(&r.reviews)?;
    let threads: Threads = parse(&r.review_comments)?;

    let mut checks: Vec<(Option<u64>, PrCheck)> = runs
        .check_runs
        .into_iter()
        .map(|c| {
            let url = c.html_url.or(c.details_url);
            let (run_id, job_id) = url.as_deref().map(run_and_job).unwrap_or_default();
            let check = PrCheck {
                name: c.name,
                state: check_run_state(&c.status, c.conclusion.as_deref()),
                required: false,
                run_id,
                job_id: run_id.and(job_id),
                url,
            };
            (Some(c.id), check)
        })
        .collect();
    checks.extend(combined.statuses.into_iter().map(|s| {
        (
            None,
            PrCheck {
                name: s.context,
                state: status_state(&s.state),
                required: false,
                run_id: None,
                job_id: None,
                url: s.target_url,
            },
        )
    }));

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
        checks: newest_per_name(checks),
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
