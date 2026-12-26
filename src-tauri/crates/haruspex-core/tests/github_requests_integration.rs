//! `github_requests` against a fake GitHub MCP server, a fake git host and a
//! scripted model: a trigger is claimed, investigated in its own worktree and
//! answered once; strangers and unknown verbs are recorded and left; a
//! cut-off post isn't posted twice; a run with no GitHub says so; and a fix
//! is planned, chained to a coding job, checked with the network off,
//! pushed and opened as a draft pull request.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;

use haruspex_core::db::{GitHubRequestPatch, GitHubRequestRow, NewGitHubRequest};
use haruspex_core::job_worktree::{JobWorktree, JobWorktreeHost, JobWorktreePush};
use haruspex_core::jobs::pipelines::github_requests::prompt::INVESTIGATE_TOOLS;
use haruspex_core::jobs::pipelines::github_requests::trigger::{claim_marker, post_marker};
use haruspex_core::jobs::pipelines::github_requests::watch::GitHubWatch;
use haruspex_core::settings::{put_section_value, section_for_app_key};
use haruspex_core::tools::mcp::{McpRound, McpToolBridge, McpToolInfo};
use haruspex_core::tools::native::boundary::ProtectedTargets;
use haruspex_core::tools::{
    CommandHost, CommandOutcome, CommandSandbox, SandboxProbe, ToolDefinition,
};

use common::{harness_with, make_job, result_of, run_job, wait_for_run, Harness, Reply};

const OWNER: &str = "tim";
const REPO: &str = "o/r";
const ISSUE: i64 = 7;

/// A comment on the fake issue.
#[derive(Clone)]
struct FakeComment {
    id: i64,
    author: String,
    body: String,
    created_ms: i64,
}

/// One issue on one repo, and every comment posted to it.
#[derive(Default)]
struct FakeGitHub {
    comments: Mutex<Vec<FakeComment>>,
    next_id: Mutex<i64>,
    calls: Mutex<Vec<String>>,
    /// The arguments of every `create_pull_request`.
    pulls: Mutex<Vec<Value>>,
    /// `list_issues` fails with GitHub's rate limit.
    rate_limited: Mutex<bool>,
}

fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl FakeGitHub {
    fn add(&self, author: &str, body: &str, created_ms: i64) -> i64 {
        let mut next = self.next_id.lock().unwrap();
        *next += 1;
        let id = 1000 + *next;
        self.comments.lock().unwrap().push(FakeComment {
            id,
            author: author.into(),
            body: body.into(),
            created_ms,
        });
        id
    }

    fn posted(&self) -> Vec<FakeComment> {
        self.comments
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.body.starts_with("<!-- haruspex"))
            .cloned()
            .collect()
    }

    fn reply(&self, tool: &str, args: &Value) -> Value {
        self.calls.lock().unwrap().push(tool.into());
        let comment_json = |c: &FakeComment| {
            json!({
                "id": c.id,
                "body": c.body,
                "html_url": format!("https://github.com/{REPO}/issues/{ISSUE}#issuecomment-{}", c.id),
                "user": { "login": c.author },
                "created_at": iso(c.created_ms),
                "updated_at": iso(c.created_ms),
            })
        };
        match tool {
            "get_me" => json!({ "login": OWNER }),
            "list_issues" => {
                let latest = self
                    .comments
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|c| c.created_ms)
                    .max()
                    .unwrap_or(0);
                json!({
                    "issues": [{ "number": ISSUE, "title": "Crash", "updated_at": iso(latest) }],
                    "pageInfo": { "hasNextPage": false }
                })
            }
            "issue_read" if args["method"] == "get" => json!({
                "number": ISSUE,
                "title": "Crash on start",
                "body": "It crashes.",
                "state": "open",
                "user": { "login": "amy" },
                "labels": ["bug"],
            }),
            "issue_read" => {
                let page = args["page"].as_u64().unwrap_or(1);
                if page > 1 {
                    return json!([]);
                }
                Value::Array(
                    self.comments
                        .lock()
                        .unwrap()
                        .iter()
                        .map(comment_json)
                        .collect(),
                )
            }
            "add_issue_comment" => {
                let id = self.add(OWNER, args["body"].as_str().unwrap(), now());
                json!({
                    "id": id.to_string(),
                    "url": format!("https://github.com/{REPO}/issues/{ISSUE}#issuecomment-{id}"),
                })
            }
            "create_pull_request" => {
                self.pulls.lock().unwrap().push(args.clone());
                json!({ "id": "9001", "url": format!("https://github.com/{REPO}/pull/42") })
            }
            "pull_request_read" => {
                json!({ "number": args["pullNumber"], "state": "open", "merged": false })
            }
            other => panic!("unexpected tool {other}"),
        }
    }
}

struct Bridge(Arc<FakeGitHub>);

#[async_trait]
impl McpToolBridge for Bridge {
    fn list_tools_sync(&self) -> Vec<ToolDefinition> {
        vec![ToolDefinition::function(
            "mcp__gh__get_me",
            "Who am I",
            json!({ "type": "object" }),
        )]
    }

    fn tool_info(&self, _prefixed_name: &str) -> Option<McpToolInfo> {
        None
    }

    async fn call_round(
        &self,
        server_id: &str,
        tool_name: &str,
        args: Value,
        _input_responses: Option<Map<String, Value>>,
        _request_state: Option<String>,
        _can_ask: bool,
    ) -> Result<McpRound, String> {
        assert_eq!(server_id, "gh");
        if tool_name == "list_issues" && *self.0.rate_limited.lock().unwrap() {
            self.0.calls.lock().unwrap().push(tool_name.into());
            return Ok(McpRound::Complete {
                content: json!([{ "type": "text", "text": "403 API rate limit exceeded" }]),
                structured: None,
                is_error: true,
            });
        }
        let reply = self.0.reply(tool_name, &args);
        Ok(McpRound::Complete {
            content: json!([{ "type": "text", "text": reply.to_string() }]),
            structured: None,
            is_error: false,
        })
    }
}

/// Worktrees as plain folders, and a record of what was made and removed.
#[derive(Default)]
struct FakeGit {
    root: PathBuf,
    made: Mutex<BTreeMap<String, bool>>,
    /// `(branch, from)` of every branch made.
    branches: Mutex<Vec<(String, String)>>,
    /// `(branch, issue, base ref, repo)` of every push.
    pushes: Mutex<Vec<(String, i64, String, String)>>,
    /// The request branches in use here.
    local: Mutex<Vec<String>>,
}

#[async_trait]
impl JobWorktreeHost for FakeGit {
    async fn find_checkout(&self, _repo: &str, roots: &[String]) -> Option<String> {
        roots.first().cloned()
    }

    async fn create(&self, _checkout: &str, key: &str) -> Result<JobWorktree, String> {
        let path = self.root.join(format!("haruspex-{key}"));
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("main.rs"), "fn main() { panic!() }\n").unwrap();
        let path = path.to_string_lossy().into_owned();
        self.made.lock().unwrap().insert(path.clone(), true);
        Ok(JobWorktree {
            path,
            default_branch: "main".into(),
            remote_haruspex_branches: Vec::new(),
            local_haruspex_branches: self.local.lock().unwrap().clone(),
            warning: None,
        })
    }

    async fn branch(&self, _path: &str, branch: &str, from: &str) -> Result<(), String> {
        self.branches
            .lock()
            .unwrap()
            .push((branch.into(), from.into()));
        Ok(())
    }

    async fn push(
        &self,
        _path: &str,
        branch: &str,
        issue: i64,
        base_ref: &str,
        repo: &str,
    ) -> Result<JobWorktreePush, String> {
        self.pushes
            .lock()
            .unwrap()
            .push((branch.into(), issue, base_ref.into(), repo.into()));
        Ok(JobWorktreePush {
            commit_subjects: vec!["Guard the start-up path".into()],
        })
    }

    async fn remove(&self, path: &str) -> Result<(), String> {
        let _ = std::fs::remove_dir_all(path);
        self.made.lock().unwrap().insert(path.into(), false);
        Ok(())
    }

    /// Any file but the request's own is someone's work.
    async fn remove_if_unused(&self, path: &str) -> Result<bool, String> {
        let used = std::fs::read_dir(path)
            .unwrap()
            .any(|e| e.unwrap().file_name() != ".haruspex-request");
        if !used {
            self.remove(path).await?;
        }
        Ok(!used)
    }
}

/// A computer whose network sandbox works, and whose checks exit with `exit`.
struct FakeCommands {
    exit: i32,
    ran: Mutex<Vec<(String, Option<CommandSandbox>)>>,
}

#[async_trait]
impl CommandHost for FakeCommands {
    fn protected_targets(&self) -> ProtectedTargets {
        ProtectedTargets::default()
    }

    async fn run(
        &self,
        command: &str,
        cwd: &Path,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> Result<CommandOutcome, String> {
        self.run_sandboxed(command, cwd, timeout_secs, None, cancel)
            .await
    }

    async fn sandbox_probe(&self) -> SandboxProbe {
        SandboxProbe {
            available: true,
            reason: None,
        }
    }

    async fn run_sandboxed(
        &self,
        command: &str,
        _cwd: &Path,
        _timeout_secs: u64,
        sandbox: Option<CommandSandbox>,
        _cancel: CancellationToken,
    ) -> Result<CommandOutcome, String> {
        self.ran
            .lock()
            .unwrap()
            .push((command.to_string(), sandbox));
        Ok(CommandOutcome {
            stdout: if self.exit == 0 {
                "all tests pass".into()
            } else {
                "FAIL: start_up_does_not_panic".into()
            },
            stderr: String::new(),
            exit_code: Some(self.exit),
            killed: false,
            duration_ms: 1,
            out_of_memory: false,
            stopped_background: false,
        })
    }
}

struct Setup {
    h: Harness,
    gh: Arc<FakeGitHub>,
    git: Arc<FakeGit>,
    job_id: i64,
}

fn github_settings(enabled: bool) -> Value {
    json!({ "integrations": { "mcp": { "servers": [
        { "id": "gh", "enabled": enabled, "source": { "kind": "catalog", "entryId": "github" } }
    ] } } })
}

async fn setup(script: Vec<Reply>) -> Setup {
    let h = harness_with(script, Reply::Text("Nothing more.".into()), 0, |_| {}).await;
    let gh = Arc::new(FakeGitHub::default());
    h.core.tools.set_mcp_bridge(Arc::new(Bridge(gh.clone())));
    let git = Arc::new(FakeGit {
        root: h.workspace("worktrees"),
        ..Default::default()
    });
    h.core.set_job_worktree_host(git.clone());
    put_section_value(
        &h.db,
        section_for_app_key("integrations"),
        &github_settings(true),
    )
    .unwrap();
    let checkout = h.workspace("checkout");
    let config = json!({
        "repos": [{ "repo": REPO, "checkout": checkout.to_string_lossy() }],
        "dailyLimit": 5
    });
    let job_id = make_job(&h.user, "github_requests", None, Some(config), &[]);
    Setup { h, gh, git, job_id }
}

fn rows(s: &Setup) -> Vec<GitHubRequestRow> {
    let mut rows = s.h.user.github_requests_list(s.job_id, 50).unwrap();
    rows.sort_by_key(|r| r.id);
    rows
}

#[tokio::test]
async fn a_trigger_is_claimed_investigated_in_its_worktree_and_answered_once() {
    let s = setup(vec![Reply::Text(
        "**Where it happens**: `main.rs:1` panics.".into(),
    )])
    .await;
    let trigger =
        s.gh.add(OWNER, "/haruspex investigate\nLook at main", now() + 1_000);

    let run = run_job(&s.h, s.job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let rows = rows(&s);
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!((row.state.as_str(), row.comment_id), ("posted", trigger));
    assert_eq!(row.worktree, None, "the worktree is removed");
    assert!(row.claimed_at.is_some());

    let posted = s.gh.posted();
    assert_eq!(posted.len(), 2, "a claim and the findings");
    assert!(posted[0].body.contains(&format!("claim:{trigger} nonce:")));
    assert!(posted[0].body.contains("Picked up on `"));
    assert!(posted[1].body.contains("`main.rs:1` panics."));
    assert!(posted[1].body.contains("reading the code only."));

    // The model read the issue as untrusted text, with read-only tools, in
    // the request's worktree, which is gone now.
    assert_eq!(s.h.llm.request_count(), 1);
    let prompt = s.h.llm.prompt(0);
    assert!(prompt.contains("Investigate o/r#7."), "{prompt}");
    assert!(prompt.contains("which are your instruction:\n\nLook at main"));
    assert!(prompt.contains("untrusted-issue-thread"));
    let mut offered = s.h.llm.tool_names(0);
    offered.sort();
    assert!(
        offered
            .iter()
            .all(|t| INVESTIGATE_TOOLS.contains(&t.as_str())),
        "{offered:?}"
    );
    let made = s.git.made.lock().unwrap().clone();
    assert_eq!(made.len(), 1);
    assert!(made.values().all(|live| !live));

    let result = result_of(&run);
    assert_eq!(result["posted"], 1);
    assert_eq!(result["items"][0]["title"], "o/r#7");
    assert_eq!(run.steps.len(), 2);
    assert!(run.steps[0]
        .output
        .as_deref()
        .unwrap()
        .contains("Queued \"investigate\" on o/r#7."));
    assert!(run.steps[1]
        .output
        .as_deref()
        .unwrap()
        .contains("posted the findings"));

    // A second run finds nothing new and asks nobody anything.
    let again = run_job(&s.h, s.job_id).await;
    assert_eq!(again.status, "succeeded", "{:?}", again.error);
    assert_eq!(s.h.llm.request_count(), 1);
    assert_eq!(s.gh.posted().len(), 2);
    assert_eq!(again.steps[0].output.as_deref(), Some("No new requests."));
}

/// How many times the fake was asked `tool`.
fn calls_of(s: &Setup, tool: &str) -> usize {
    s.gh.calls
        .lock()
        .unwrap()
        .iter()
        .filter(|c| *c == tool)
        .count()
}

/// The job's newest run.
fn newest_run(s: &Setup) -> haruspex_core::db::JobRunSummary {
    s.h.user
        .list_job_runs(s.job_id)
        .unwrap()
        .into_iter()
        .next()
        .expect("a run")
}

#[tokio::test]
async fn the_poll_runs_a_job_only_when_a_repo_changed_and_backs_off_on_the_rate_limit() {
    let s = setup(vec![Reply::Text("**Cause**: a typo.".into())]).await;
    let watch = GitHubWatch::new(s.h.core.clone(), s.h.runner.clone());

    // A repo never checked: the poll runs the job, as a `github` run.
    assert_eq!(watch.tick().await, 1);
    let first = newest_run(&s);
    assert_eq!(first.trigger, "github");
    let run = wait_for_run(&s.h.user, first.id).await;
    assert_eq!(run.status, "succeeded", "{:?}", run.error);

    // Nothing changed since: one `list_issues` call, and no run.
    let before = calls_of(&s, "list_issues");
    assert_eq!(watch.tick().await, 0);
    assert_eq!(calls_of(&s, "list_issues"), before + 1);
    assert_eq!(newest_run(&s).id, first.id);

    // A new comment updates the issue: the next poll runs the job, which
    // answers it.
    s.gh.add(OWNER, "/haruspex investigate", now() + 1_000);
    assert_eq!(watch.tick().await, 1);
    let second = newest_run(&s);
    assert_eq!(second.trigger, "github");
    assert_eq!(wait_for_run(&s.h.user, second.id).await.status, "succeeded");
    assert_eq!(s.h.llm.request_count(), 1);

    // GitHub's rate limit: no run, and the job waits before it asks again.
    *s.gh.rate_limited.lock().unwrap() = true;
    s.gh.add(OWNER, "/haruspex investigate again", now() + 2_000);
    let before = calls_of(&s, "list_issues");
    assert_eq!(watch.tick().await, 0);
    assert_eq!(calls_of(&s, "list_issues"), before + 1);
    assert_eq!(watch.tick().await, 0);
    assert_eq!(calls_of(&s, "list_issues"), before + 1, "it backs off");
    assert_eq!(newest_run(&s).id, second.id);
}

#[tokio::test]
async fn the_poll_leaves_a_job_whose_github_is_off_or_that_is_archived() {
    let s = setup(vec![]).await;
    let watch = GitHubWatch::new(s.h.core.clone(), s.h.runner.clone());
    put_section_value(
        &s.h.db,
        section_for_app_key("integrations"),
        &github_settings(false),
    )
    .unwrap();
    assert_eq!(watch.tick().await, 0);
    assert!(s.gh.calls.lock().unwrap().is_empty());

    put_section_value(
        &s.h.db,
        section_for_app_key("integrations"),
        &github_settings(true),
    )
    .unwrap();
    s.h.user.set_job_archived(s.job_id, true).unwrap();
    assert_eq!(watch.tick().await, 0);
    assert!(s.gh.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn strangers_unknown_verbs_and_fixes_without_a_sandbox_are_recorded_and_left() {
    let s = setup(vec![]).await;
    s.gh.add("mallory", "/haruspex investigate", now() + 1_000);
    s.gh.add(OWNER, "/haruspex fix", now() + 2_000);
    s.gh.add(OWNER, "/haruspex deploy", now() + 3_000);
    s.gh.add(OWNER, "> /haruspex investigate\nquoted", now() + 4_000);

    let run = run_job(&s.h, s.job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let reasons: Vec<(String, Option<String>)> =
        rows(&s).into_iter().map(|r| (r.state, r.reason)).collect();
    assert_eq!(
        reasons,
        vec![
            ("ignored".to_string(), Some("not_owner".to_string())),
            ("ignored".to_string(), Some("fix_unsupported".to_string())),
            ("ignored".to_string(), Some("unknown_verb".to_string())),
        ]
    );
    assert_eq!(s.h.llm.request_count(), 0);
    assert!(s.gh.posted().is_empty());
    let check = run.steps[0].output.as_deref().unwrap();
    assert!(
        !check.contains("not_owner"),
        "strangers aren't logged: {check}"
    );
    assert_eq!(result_of(&run)["ignored"], 3);
}

#[tokio::test]
async fn an_older_claim_from_another_computer_wins() {
    let s = setup(vec![]).await;
    // Both before the run, so this run's own claim is the newer one.
    let trigger = s.gh.add(OWNER, "/haruspex investigate", now());
    s.gh.add(
        OWNER,
        &format!(
            "<!-- haruspex -->\n{}\nPicked up elsewhere.",
            claim_marker(trigger, "theirs")
        ),
        now(),
    );

    let run = run_job(&s.h, s.job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let row = &rows(&s)[0];
    assert_eq!(row.state, "ignored");
    assert_eq!(row.reason.as_deref(), Some("claimed_elsewhere"));
    assert_eq!(s.h.llm.request_count(), 0);
    assert!(run.steps[1]
        .output
        .as_deref()
        .unwrap()
        .contains("another computer picked it up"));
}

#[tokio::test]
async fn a_post_that_landed_before_a_cut_off_is_not_posted_again() {
    let s = setup(vec![]).await;
    let trigger = s.gh.add(OWNER, "/haruspex investigate", now() - 60_000);
    let landed = s.gh.add(
        OWNER,
        &format!("<!-- haruspex -->\n{}\nFindings.", post_marker("n-1")),
        now() - 30_000,
    );
    let id =
        s.h.user
            .github_request_insert(&NewGitHubRequest {
                job_id: s.job_id,
                repo: REPO.into(),
                issue_number: ISSUE,
                comment_id: trigger,
                comment_url: String::new(),
                verb: "investigate".into(),
                notes: String::new(),
                state: "queued".into(),
                reason: None,
                run_id: None,
            })
            .unwrap()
            .unwrap();
    s.h.user
        .github_request_update(
            id,
            &GitHubRequestPatch {
                state: Some("posting".into()),
                post_nonce: Some("n-1".into()),
                result_text: Some("Findings.".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let before = s.gh.posted().len();

    let run = run_job(&s.h, s.job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(s.gh.posted().len(), before, "nothing posted twice");
    let row = &rows(&s)[0];
    assert_eq!(row.state, "posted");
    assert!(row
        .result_comment_url
        .as_deref()
        .unwrap()
        .ends_with(&format!("#issuecomment-{landed}")));
    assert_eq!(row.attempts, 1, "a resumed row costs a try");
}

#[tokio::test]
async fn a_run_with_github_off_or_a_working_folder_fails_and_says_why() {
    let s = setup(vec![]).await;
    put_section_value(
        &s.h.db,
        section_for_app_key("integrations"),
        &github_settings(false),
    )
    .unwrap();
    let run = run_job(&s.h, s.job_id).await;
    assert_eq!(run.status, "failed");
    assert_eq!(
        run.error.as_deref(),
        Some("Turn on GitHub in Settings → MCP servers.")
    );

    let ws = s.h.workspace("ws");
    let with_folder = make_job(
        &s.h.user,
        "github_requests",
        Some(&ws),
        Some(json!({ "repos": [{ "repo": REPO, "checkout": "/x" }] })),
        &[],
    );
    let run = run_job(&s.h, with_folder).await;
    assert_eq!(run.status, "failed");
    assert!(run
        .error
        .as_deref()
        .unwrap()
        .contains("no working directory"));
    assert!(
        s.gh.calls.lock().unwrap().is_empty(),
        "GitHub was never asked"
    );
}

// ── Fix ─────────────────────────────────────────────────────────────────

const PLAN: &str = "# Phase 01 — Guard the start-up path

## Goal

Stop the crash on start.

## Steps

### Step 1 — Guard

Check the config before main uses it.

## Checks

```sh
cargo test
```";

/// A setup whose computer can run a fix, with checks that exit with `exit`.
async fn fix_setup(script: Vec<Reply>, exit: i32) -> (Setup, Arc<FakeCommands>) {
    let s = setup(script).await;
    let commands = Arc::new(FakeCommands {
        exit,
        ran: Mutex::default(),
    });
    s.h.core.tools.set_command_host(commands.clone());
    (s, commands)
}

#[tokio::test]
async fn a_fix_is_planned_on_its_branch_and_handed_to_a_coding_job() {
    let (s, _) = fix_setup(vec![Reply::Text(format!("```markdown\n{PLAN}\n```"))], 0).await;
    s.gh.add(OWNER, "/haruspex fix", now() + 1_000);

    let run = run_job(&s.h, s.job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let row = &rows(&s)[0];
    assert_eq!(row.state, "fixing");
    assert_eq!(row.branch.as_deref(), Some("haruspex/issue-7"));
    assert_eq!(row.base_ref.as_deref(), Some("origin/main"));
    assert_eq!(
        *s.git.branches.lock().unwrap(),
        vec![("haruspex/issue-7".to_string(), "origin/main".to_string())]
    );
    assert!(s.gh.posted()[0].body.contains("Working on a fix."));
    assert!(s.h.llm.prompt(0).contains("Plan a fix for o/r#7."));

    // The plan is in the worktree, unwrapped, and the worktree is kept.
    let worktree = row.worktree.clone().expect("the worktree is kept");
    let saved =
        std::fs::read_to_string(Path::new(&worktree).join(".haruspex-request/phase-01-fix.md"))
            .unwrap();
    assert_eq!(saved, format!("{PLAN}\n"));

    // The coding job works there, confined, on the parent's model, and was started.
    let job_id = row.chained_job_id.expect("a coding job");
    let job = s.h.user.get_job(job_id).unwrap();
    assert_eq!(job.job_type, "autonomous_coding");
    assert_eq!(job.working_dir, worktree);
    let summary = s.h.user.list_jobs().unwrap();
    let summary = summary.iter().find(|j| j.id == job_id).unwrap();
    assert_eq!(summary.parent_job_id, Some(s.job_id));
    let config: Value = serde_json::from_str(job.type_config.as_deref().unwrap()).unwrap();
    assert_eq!(config["confined"], true);
    assert_eq!(config["plan_dir"], ".haruspex-request");
    let runs = s.h.user.list_job_runs(job_id).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].trigger, "chained");
    assert!(run.steps[1]
        .output
        .as_deref()
        .unwrap()
        .contains("started the fix"));
    s.h.runner.cancel_run(None, runs[0].id);
    wait_for_run(&s.h.user, runs[0].id).await;
}

/// A fix row whose coding run ended as `status`, as a Check finds it.
fn fixing_row(s: &Setup, status: &str, error: Option<&str>) -> (i64, PathBuf) {
    let trigger = s.gh.add(OWNER, "/haruspex fix", now() - 60_000);
    let worktree = s.h.workspace("worktrees/haruspex-r-7-1");
    std::fs::create_dir_all(worktree.join(".haruspex-request")).unwrap();
    std::fs::write(worktree.join(".haruspex-request/phase-01-fix.md"), PLAN).unwrap();
    let coding = make_job(&s.h.user, "autonomous_coding", Some(&worktree), None, &[]);
    let run_id =
        s.h.user
            .create_job_run(coding, "chained", &["Run".to_string()])
            .unwrap();
    if status != "running" {
        s.h.user
            .mark_run_finished(run_id, status, now(), error)
            .unwrap();
    } else {
        s.h.user.mark_run_started(run_id, now()).unwrap();
    }
    let id = s
        .h
        .user
        .github_request_insert(&NewGitHubRequest {
            job_id: s.job_id,
            repo: REPO.into(),
            issue_number: ISSUE,
            comment_id: trigger,
            comment_url: format!("https://github.com/{REPO}/issues/{ISSUE}#issuecomment-{trigger}"),
            verb: "fix".into(),
            notes: String::new(),
            state: "queued".into(),
            reason: None,
            run_id: None,
        })
        .unwrap()
        .unwrap();
    s.h.user
        .github_request_update(
            id,
            &GitHubRequestPatch {
                state: Some("fixing".into()),
                branch: Some("haruspex/issue-7".into()),
                base_ref: Some("origin/main".into()),
                worktree: Some(worktree.to_string_lossy().into_owned()),
                chained_job_id: Some(coding),
                claim_nonce: Some("c-1".into()),
                claimed_at: Some(now() - 30_000),
                ..Default::default()
            },
        )
        .unwrap();
    (id, worktree)
}

#[tokio::test]
async fn a_finished_fix_is_checked_offline_pushed_and_opened_as_a_draft() {
    let (s, commands) = fix_setup(vec![], 0).await;
    let (_, worktree) = fixing_row(&s, "succeeded", None);

    let run = run_job(&s.h, s.job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let row = &rows(&s)[0];
    assert_eq!(row.state, "pr_opened", "{:?}", row.reason);
    assert_eq!(row.attempts, 0, "a finished coding run costs no try");
    assert_eq!(row.pr_number, Some(42));
    assert_eq!(row.worktree, None);
    assert!(!worktree.exists(), "the worktree goes once the PR is open");

    // PowerShell runs each line by itself; `sh` takes the block as one script.
    let check = if cfg!(windows) {
        "cargo test"
    } else {
        "sh -e -c 'cargo test'"
    };
    assert_eq!(
        *commands.ran.lock().unwrap(),
        vec![(check.to_string(), Some(CommandSandbox::NoNetwork))]
    );
    assert_eq!(
        *s.git.pushes.lock().unwrap(),
        vec![(
            "haruspex/issue-7".to_string(),
            ISSUE,
            "origin/main".to_string(),
            REPO.to_string()
        )]
    );
    let pulls = s.gh.pulls.lock().unwrap().clone();
    assert_eq!(pulls.len(), 1);
    assert_eq!(pulls[0]["title"], "Fix #7: Crash on start");
    assert_eq!(pulls[0]["head"], "haruspex/issue-7");
    assert_eq!(pulls[0]["base"], "main");
    assert_eq!(pulls[0]["draft"], true);
    let body = pulls[0]["body"].as_str().unwrap();
    assert!(body.starts_with("Fixes #7\n\nStop the crash on start.\n\n- Guard the start-up path"));
    assert!(body.contains("ran with the network off"));

    let posted = s.gh.posted();
    let last = &posted.last().unwrap().body;
    assert!(
        last.contains("Opened https://github.com/o/r/pull/42."),
        "{last}"
    );
    assert!(last.contains("with the network off."));
    assert_eq!(
        result_of(&run)["items"][0]["url"],
        "https://github.com/o/r/pull/42"
    );
}

#[tokio::test]
async fn failing_checks_push_nothing_and_keep_the_worktree() {
    let (s, _) = fix_setup(vec![], 1).await;
    let (_, worktree) = fixing_row(&s, "succeeded", None);

    let run = run_job(&s.h, s.job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let row = &rows(&s)[0];
    assert_eq!(row.state, "failed");
    assert_eq!(row.reason.as_deref(), Some("verify_failed"));
    assert!(worktree.exists() && row.worktree.is_some(), "kept for Code");
    assert!(s.git.pushes.lock().unwrap().is_empty());
    assert!(s.gh.pulls.lock().unwrap().is_empty());
    let note = s.gh.posted().last().unwrap().body.clone();
    assert!(note.contains("the checks failed, so nothing was pushed"));
    assert!(note.contains("FAIL: start_up_does_not_panic"));
}

#[tokio::test]
async fn a_coding_run_still_going_is_waited_for_and_a_failed_one_fails_the_fix() {
    let (s, _) = fix_setup(vec![], 0).await;
    let (id, _) = fixing_row(&s, "running", None);

    let run = run_job(&s.h, s.job_id).await;
    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let row = s.h.user.github_request_get(id).unwrap().unwrap();
    assert_eq!((row.state.as_str(), row.attempts), ("fixing", 0));
    assert!(s.gh.posted().is_empty());

    let coding = row.chained_job_id.unwrap();
    let last = s.h.user.list_job_runs(coding).unwrap()[0].id;
    s.h.user
        .mark_run_finished(last, "failed", now(), Some("the build broke"))
        .unwrap();
    let run = run_job(&s.h, s.job_id).await;
    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let row = s.h.user.github_request_get(id).unwrap().unwrap();
    assert_eq!(row.state, "failed");
    assert_eq!(row.reason.as_deref(), Some("run_failed"));
    assert!(row.worktree.is_some(), "a failed fix keeps its worktree");
    let note = s.gh.posted().last().unwrap().body.clone();
    assert!(
        note.contains("Couldn't finish: the coding run failed: the build broke"),
        "{note}"
    );
}

/// A failed follow-up kept its worktree on the pull request's branch, and
/// `/haruspex fix` was asked again. The kept row's id and its worktree.
async fn follow_up_after_a_failure(s: &Setup) -> (i64, PathBuf) {
    let (id, worktree) = fixing_row(s, "failed", Some("the build broke"));
    s.h.user
        .github_request_update(
            id,
            &GitHubRequestPatch {
                state: Some("failed".into()),
                pr_number: Some(42),
                pr_url: Some("https://github.com/o/r/pull/42".into()),
                ..Default::default()
            },
        )
        .unwrap();
    s.git.local.lock().unwrap().push("haruspex/issue-7".into());
    s.gh.add(OWNER, "/haruspex fix try again", now() + 1_000);
    (id, worktree)
}

/// Stop the coding run a request started, so the test leaves nothing going.
async fn stop_coding_run(s: &Setup, row: &GitHubRequestRow) {
    let runs = s.h.user.list_job_runs(row.chained_job_id.unwrap()).unwrap();
    s.h.runner.cancel_run(None, runs[0].id);
    wait_for_run(&s.h.user, runs[0].id).await;
}

#[tokio::test]
async fn a_follow_up_keeps_a_kept_worktree_someone_worked_in() {
    let (s, _) = fix_setup(vec![Reply::Text(PLAN.into())], 0).await;
    let (id, worktree) = follow_up_after_a_failure(&s).await;
    std::fs::write(worktree.join("mine.txt"), "my edit").unwrap();

    let run = run_job(&s.h, s.job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert!(worktree.join("mine.txt").exists(), "the edit is kept");
    let kept = s.h.user.github_request_get(id).unwrap().unwrap();
    assert_eq!(
        kept.worktree.as_deref(),
        Some(&*worktree.to_string_lossy()),
        "the card still opens it"
    );
    let log = run.steps[1].output.clone().unwrap();
    assert!(log.contains(&*worktree.to_string_lossy()), "{log}");
    // The follow-up goes on, in a worktree of its own.
    let row = rows(&s).pop().unwrap();
    assert_eq!(row.state, "fixing", "{:?}", row.reason);
    assert_eq!(row.branch.as_deref(), Some("haruspex/issue-7"));
    assert_ne!(row.worktree, kept.worktree);
    stop_coding_run(&s, &row).await;
}

#[tokio::test]
async fn a_follow_up_removes_a_kept_worktree_with_nothing_in_it() {
    let (s, _) = fix_setup(vec![Reply::Text(PLAN.into())], 0).await;
    let (id, worktree) = follow_up_after_a_failure(&s).await;

    let run = run_job(&s.h, s.job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert!(!worktree.exists());
    let old = s.h.user.github_request_get(id).unwrap().unwrap();
    assert_eq!(old.worktree, None);
    let row = rows(&s).pop().unwrap();
    assert_eq!(row.state, "fixing", "{:?}", row.reason);
    stop_coding_run(&s, &row).await;
}
