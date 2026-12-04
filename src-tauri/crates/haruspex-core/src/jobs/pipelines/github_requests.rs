//! `github_requests` unattended pipeline: loads tracked GitHub issue/PR requests
//! from SQLite (`db::github_requests`), inspects configured repos via GitHub
//! MCP / workspace code tools, triages actionable items, and writes a structured
//! triage report artefact.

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
    if let Ok(rows) = ctx.core.db.github_requests_open(ctx.job.id) {
        for r in rows.iter().take(50) {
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
    if !tracked_lines.is_empty() {
        prompt.push_str("\nTracked SQLite GitHub requests:\n");
        prompt.push_str(&tracked_lines.join("\n"));
        prompt.push('\n');
    } else {
        prompt.push_str("\nNo pending rows in local github_requests table yet; inspect repository state and any connected GitHub MCP tools to identify open items.\n");
    }
    prompt.push_str("\nInspect relevant code files if a workspace is attached, classify each item (urgent / needs-review / actionable-fix / blocked), and output a prioritized markdown triage report.");

    ctx.emit_progress("Analyzing GitHub issues and PRs");
    let system = "You are Haruspex running an unattended GitHub Requests triage & resolution job. Use available GitHub MCP tools and read-only codebase tools (`code_grep`, `code_glob`, `fs_read_text`, `search_code`) to ground every recommendation in real issues and code.";
    let answer = ctx.run_turn("github", system, prompt, 10).await?;

    // Write triage report artefact if a workspace is configured.
    if let Some(wd) = &ctx.workdir {
        if let Ok(dest) = crate::tools::native::fs::resolve_path("GITHUB_TRIAGE.md", Some(wd)) {
            let _ = std::fs::write(&dest, &answer);
        }
    }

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
