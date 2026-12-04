//! `github_requests` against a fake GitHub MCP server, a fake git host and a
//! scripted model: a trigger is claimed, investigated in its own worktree and
//! answered once; strangers, fixes and old comments are recorded and left;
//! a cut-off post isn't posted twice; and a run with no GitHub says so.
//!
//! The Rust side of `pipeline.test.ts` in
//! `src/lib/agent/jobs/types/github-requests/`. The type is still the
//! window's (#1541), so these runs opt in with `set_allow_unported`.

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{json, Map, Value};

use haruspex_core::db::{GitHubRequestPatch, GitHubRequestRow, NewGitHubRequest};
use haruspex_core::jobs::pipelines::github_requests::prompt::INVESTIGATE_TOOLS;
use haruspex_core::jobs::pipelines::github_requests::trigger::{claim_marker, post_marker};
use haruspex_core::jobs::worktree::{JobWorktree, JobWorktreeHost, JobWorktreePush};
use haruspex_core::settings::{put_section_value, section_for_app_key};
use haruspex_core::tools::mcp::{McpRound, McpToolBridge, McpToolInfo};
use haruspex_core::tools::ToolDefinition;

use common::{harness_with, make_job, result_of, run_job, Harness, Reply};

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
    ) -> Result<McpRound, String> {
        assert_eq!(server_id, "gh");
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
            local_haruspex_branches: Vec::new(),
            warning: None,
        })
    }

    async fn branch(&self, _path: &str, _branch: &str, _from: &str) -> Result<(), String> {
        unreachable!("no fix in this port yet")
    }

    async fn push(
        &self,
        _path: &str,
        _branch: &str,
        _issue: i64,
        _base_ref: &str,
        _repo: &str,
    ) -> Result<JobWorktreePush, String> {
        unreachable!("no fix in this port yet")
    }

    async fn remove(&self, path: &str) -> Result<(), String> {
        let _ = std::fs::remove_dir_all(path);
        self.made.lock().unwrap().insert(path.into(), false);
        Ok(())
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
    h.runner.set_allow_unported(true);
    let gh = Arc::new(FakeGitHub::default());
    h.core.tools.set_mcp_bridge(Arc::new(Bridge(gh.clone())));
    let git = Arc::new(FakeGit {
        root: h.workspace("worktrees"),
        made: Mutex::default(),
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
    let job_id = make_job(&h.db, "github_requests", None, Some(config), &[]);
    Setup { h, gh, git, job_id }
}

fn rows(s: &Setup) -> Vec<GitHubRequestRow> {
    let mut rows = s.h.db.github_requests_list(s.job_id, 50).unwrap();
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

#[tokio::test]
async fn strangers_old_comments_and_fixes_are_recorded_and_left() {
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
        s.h.db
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
    s.h.db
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
        &s.h.db,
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
