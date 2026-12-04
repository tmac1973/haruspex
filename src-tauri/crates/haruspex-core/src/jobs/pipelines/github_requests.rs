//! `github_requests`, a port in progress. NOT at parity with
//! `src/lib/agent/jobs/types/github-requests/` (#1541): the desktop window
//! runs this job type. This module never talks to GitHub: it does not poll
//! issues, parse `/haruspex` commands, claim a request, investigate, open a
//! worktree, push or open a pull request. It only asks the model to triage
//! the request rows the desktop pipeline already stored, and does nothing
//! when there are none.
//!
//! The request rows and poll cursors are in this crate (`db/github_requests`).
//! What a real port still needs here, and today exists only in the app
//! crate or the window:
//!
//! - GitHub itself. The TypeScript pipeline calls the catalog's GitHub MCP
//!   server with no model (`mcp_call_tool` on the app's `McpSupervisor`),
//!   and picks the server from the window's MCP state and settings
//!   (`src/lib/github/mcp.ts`). Core has only `McpToolBridge`: prefixed tool
//!   names for a model turn, text out, no way to ask which server is GitHub's
//!   or whether it is connected.
//! - Job worktrees: `job_worktree_create`, `_branch`, `_push` and `_remove`
//!   (`src-tauri/src/code_tools/job_worktree.rs`) and `code_checkout_find`
//!   (`code_tools/checkout.rs`).
//! - The network-off checks of a fix: `command_sandbox_probe` and
//!   `run_command_capture` (`src-tauri/src/command_sandbox.rs`).
//! - `system_host_name` (`src-tauri/src/host_util.rs`), for the claim comment.
//! - A turn in a folder other than the job's: the job has no working
//!   directory, and each request runs in its own worktree.
//! - `/haruspex fix` chains an `autonomous_coding` job and waits for it
//!   across runs (`fix.ts`, `fixJob.ts`); that type runs in the window too.

use crate::jobs::output::{JobOutputItem, JobRunOutput};
use crate::jobs::pipelines::PipelineContext;

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    ctx.emit_progress("Loading GitHub requests and repository context");
    let cfg = ctx.type_config();
    let repos: Vec<String> = cfg
        .get("repos")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let repo_single = cfg
        .get("repo")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);

    let mut tracked_lines = Vec::new();
    let mut items = Vec::new();
    for r in ctx
        .core
        .db
        .github_requests_open(ctx.job.id)?
        .iter()
        .take(50)
    {
        tracked_lines.push(format!(
            "- {}#{} [{}] /{} — {} ({})",
            r.repo, r.issue_number, r.state, r.verb, r.notes, r.comment_url
        ));
        items.push(JobOutputItem {
            title: format!("{}#{} [{}] /{}", r.repo, r.issue_number, r.state, r.verb),
            url: Some(r.comment_url.clone()),
            summary: r
                .pr_url
                .clone()
                .or_else(|| r.reason.clone())
                .unwrap_or_else(|| r.state.clone()),
        });
    }
    // With nothing stored there is nothing real to triage, and a model asked
    // anyway would make requests up.
    if tracked_lines.is_empty() {
        let summary = "No open GitHub requests.".to_string();
        return Ok(JobRunOutput {
            kind: "github_requests".into(),
            title: ctx.job.name.clone(),
            summary: summary.clone(),
            markdown: summary,
            items: Vec::new(),
            notebook_id: None,
        });
    }

    let target_repos = if !repos.is_empty() {
        repos.join(", ")
    } else if let Some(single) = repo_single {
        single
    } else {
        "configured repository".into()
    };

    let mut prompt = format!(
        "Triage GitHub issues, pull requests, and tracked requests for '{}' ({target_repos}).\n",
        ctx.job.name
    );
    prompt.push_str("\nTracked GitHub requests:\n");
    prompt.push_str(&tracked_lines.join("\n"));
    prompt.push_str("\n\nInspect relevant code files if a workspace is attached, classify each item (urgent / needs-review / actionable-fix / blocked), and output a prioritized markdown triage report. Report only on the requests listed above.");

    ctx.emit_progress("Triaging tracked GitHub requests");
    let system = "You are Haruspex triaging the GitHub requests listed in the message. Use the read-only codebase tools (`code_grep`, `code_glob`, `fs_read_text`, `search_code`) to ground every recommendation in real code. Never invent an issue or pull request.";
    let answer = ctx.run_turn("github", system, prompt, 10).await?;

    let summary = answer
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("GitHub triage ready")
        .chars()
        .take(200)
        .collect();

    Ok(JobRunOutput {
        kind: "github_requests".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown: answer,
        items: items.iter().map(JobOutputItem::to_value).collect(),
        notebook_id: None,
    })
}
