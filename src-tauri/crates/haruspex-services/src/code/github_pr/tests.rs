//! Fixtures are real replies, trimmed: `gh api graphql` with
//! [`gh::SNAPSHOT_QUERY`] and github-mcp-server v1.12.0's tools, on
//! tmac1973/haruspex#1402 (open, checks running), #1380 (merged, a re-run
//! `guide` check) and two github/github-mcp-server PRs for comments,
//! reviews and review threads. Failures, conflicts and queues are those
//! replies with fields changed.

use super::gh::{self, GhOutput, GhRunner};
use super::mcp::{self, McpCall, Replies};
use super::*;
use serde_json::{json, Value};
use std::sync::Mutex;

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/src/code/github_pr/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn fixture_json(name: &str) -> Value {
    serde_json::from_str(&fixture(name)).unwrap()
}

fn haruspex(number: u64) -> PrRef {
    PrRef {
        repo: "tmac1973/haruspex".into(),
        number,
    }
}

fn check<'a>(snap: &'a PrSnapshot, name: &str) -> &'a PrCheck {
    snap.checks
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("no check {name}"))
}

// ── Fakes ───────────────────────────────────────────────────────────────

/// Answers each call with the first reply whose prefix matches: each of its
/// words starts the argument in that position (`repos/` matches
/// `repos/o/n`). Records the calls.
#[derive(Default)]
pub struct FakeGh {
    installed: bool,
    replies: Vec<(Vec<String>, GhOutput)>,
    pub calls: Mutex<Vec<Vec<String>>>,
}

impl FakeGh {
    pub fn installed() -> Self {
        Self {
            installed: true,
            ..Default::default()
        }
    }

    pub fn reply(mut self, prefix: &[&str], code: i32, stdout: &str, stderr: &str) -> Self {
        self.replies.push((
            prefix.iter().map(|s| s.to_string()).collect(),
            GhOutput {
                code,
                stdout: stdout.into(),
                stderr: stderr.into(),
            },
        ));
        self
    }

    pub fn ok(self, prefix: &[&str], stdout: &str) -> Self {
        self.reply(prefix, 0, stdout, "")
    }

    fn calls(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap().clone()
    }
}

impl GhRunner for FakeGh {
    fn run(&self, args: Vec<String>) -> crate::server_util::BoxFuture<PrResult<GhOutput>> {
        self.calls.lock().unwrap().push(args.clone());
        let found = self
            .replies
            .iter()
            .find(|(prefix, _)| {
                prefix.len() <= args.len()
                    && prefix
                        .iter()
                        .zip(&args)
                        .all(|(p, a)| a.starts_with(p.as_str()))
            })
            .map(|(_, out)| out.clone());
        Box::pin(
            async move { found.ok_or_else(|| PrError::Io(format!("no fake reply for {args:?}"))) },
        )
    }

    fn available(&self) -> crate::server_util::BoxFuture<bool> {
        let ok = self.installed;
        Box::pin(async move { ok })
    }
}

/// Answers by tool name, or `pull_request_read:<method>`.
#[derive(Default)]
pub struct FakeMcp {
    ready: bool,
    replies: Vec<(String, String)>,
    pub calls: Mutex<Vec<(String, Value)>>,
}

impl FakeMcp {
    pub fn ready() -> Self {
        Self {
            ready: true,
            ..Default::default()
        }
    }

    pub fn ok(mut self, key: &str, text: &str) -> Self {
        self.replies.push((key.into(), text.into()));
        self
    }
}

impl McpCall for FakeMcp {
    fn call(&self, tool: String, args: Value) -> crate::server_util::BoxFuture<PrResult<String>> {
        let key = match args.get("method").and_then(Value::as_str) {
            Some(m) => format!("{tool}:{m}"),
            None => tool.clone(),
        };
        self.calls.lock().unwrap().push((tool, args));
        let found = self
            .replies
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, t)| t.clone());
        Box::pin(
            async move { found.ok_or_else(|| PrError::Io(format!("no fake reply for {key}"))) },
        )
    }

    fn ready(&self) -> crate::server_util::BoxFuture<bool> {
        let ok = self.ready;
        Box::pin(async move { ok })
    }
}

/// The gh snapshot fixture `name`, changed by `edit` on its PR node.
fn gh_snapshot_with(name: &str, number: u64, edit: impl FnOnce(&mut Value)) -> PrSnapshot {
    let mut reply = fixture_json(name);
    edit(reply.pointer_mut("/data/repository/pullRequest").unwrap());
    gh::parse_snapshot(&haruspex(number), &reply.to_string()).unwrap()
}

fn contexts(pr: &mut Value) -> &mut Vec<Value> {
    pr.pointer_mut("/commits/nodes/0/commit/statusCheckRollup/contexts/nodes")
        .unwrap()
        .as_array_mut()
        .unwrap()
}

fn set_check(pr: &mut Value, name: &str, status: &str, conclusion: Option<&str>) {
    for c in contexts(pr) {
        if c["name"] == name {
            c["status"] = json!(status);
            c["conclusion"] = json!(conclusion);
        }
    }
}

// ── gh snapshots ────────────────────────────────────────────────────────

#[test]
fn gh_open_pr_with_checks_running() {
    let snap = gh::parse_snapshot(&haruspex(1402), &fixture("gh-open.json")).unwrap();
    assert_eq!(snap.pr, haruspex(1402));
    assert_eq!(snap.node_id, "PR_kwDORzR2oc8AAAABShmebQ");
    assert_eq!(snap.url, "https://github.com/tmac1973/haruspex/pull/1402");
    assert_eq!(snap.title, "chore(main): release 0.2.27");
    assert_eq!(snap.state, PrState::Open);
    assert_eq!(
        snap.head_branch,
        "release-please--branches--main--components--haruspex"
    );
    assert_eq!(snap.head_sha, "be9b78c83b44bfc851c2e088f28b2a616e8d3cfe");
    assert_eq!(snap.base_branch, "main");
    assert_eq!(snap.mergeable, Mergeable::Clean);
    assert_eq!(snap.author, "haruspex-release");
    assert!(!snap.auto_merge_enabled && !snap.is_merge_queue && !snap.merge_queue_base);
    assert!(snap.comments.is_empty());
    // `conventional` ran twice; one check per name.
    let names: Vec<&str> = snap.checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names.iter().filter(|n| **n == "conventional").count(), 1);
    assert_eq!(snap.checks.len(), 13);
    assert_eq!(
        check(&snap, "windows").state,
        CheckState::Success,
        "skipped passes"
    );
    let frontend = check(&snap, "frontend");
    assert_eq!(frontend.state, CheckState::Success);
    assert_eq!(frontend.run_id, Some(46190206529));
    assert_eq!(frontend.job_id, Some(141119732057));
    assert!(frontend
        .url
        .as_deref()
        .unwrap()
        .ends_with("/job/141119732057"));
}

#[test]
fn gh_rerun_check_takes_the_newest_run() {
    let snap = gh::parse_snapshot(&haruspex(1380), &fixture("gh-merged.json")).unwrap();
    assert_eq!(snap.state, PrState::Merged);
    assert_eq!(snap.mergeable, Mergeable::Unknown);
    // The first `guide` run was cancelled when the PR was labelled; the
    // second passed. Only the second counts.
    let guide = check(&snap, "guide");
    assert_eq!(guide.state, CheckState::Success);
    assert_eq!(guide.job_id, Some(140811608618));
    assert!(guide.required);
}

#[test]
fn gh_failed_timed_out_and_cancelled_checks_fail() {
    let snap = gh_snapshot_with("gh-open.json", 1402, |pr| {
        set_check(pr, "backend", "COMPLETED", Some("FAILURE"));
        set_check(pr, "e2e-app", "COMPLETED", Some("TIMED_OUT"));
        set_check(pr, "e2e-ui", "COMPLETED", Some("CANCELLED"));
    });
    for name in ["backend", "e2e-app", "e2e-ui"] {
        assert_eq!(check(&snap, name).state, CheckState::Failure, "{name}");
    }
    let backend = check(&snap, "backend");
    assert_eq!(backend.run_id, Some(46190206529));
    assert_eq!(backend.job_id, Some(141119111719));
}

#[test]
fn gh_running_check_is_pending() {
    let snap = gh_snapshot_with("gh-open.json", 1402, |pr| {
        set_check(pr, "backend", "IN_PROGRESS", None);
        set_check(pr, "e2e-ui", "QUEUED", None);
    });
    assert_eq!(check(&snap, "backend").state, CheckState::Pending);
    assert_eq!(check(&snap, "e2e-ui").state, CheckState::Pending);
}

#[test]
fn gh_status_context_maps_like_a_check() {
    let snap = gh_snapshot_with("gh-open.json", 1402, |pr| {
        contexts(pr).push(json!({
            "__typename": "StatusContext",
            "context": "ci/legacy",
            "state": "ERROR",
            "targetUrl": "https://ci.example/1",
            "isRequired": true
        }));
    });
    let legacy = check(&snap, "ci/legacy");
    assert_eq!(legacy.state, CheckState::Failure);
    assert!(legacy.required);
    assert_eq!((legacy.run_id, legacy.job_id), (None, None));
}

#[test]
fn gh_conflicting_pr() {
    let snap = gh_snapshot_with("gh-open.json", 1402, |pr| {
        pr["mergeable"] = json!("CONFLICTING");
    });
    assert_eq!(snap.mergeable, Mergeable::Conflicting);
}

#[test]
fn gh_merge_queue_and_auto_merge() {
    let snap = gh_snapshot_with("gh-open.json", 1402, |pr| {
        pr["isInMergeQueue"] = json!(true);
        pr["isMergeQueueEnabled"] = json!(true);
        pr["autoMergeRequest"] = json!({ "enabledAt": "2026-11-28T00:00:00Z" });
    });
    assert!(snap.is_merge_queue && snap.merge_queue_base && snap.auto_merge_enabled);
}

#[test]
fn gh_comments_reviews_and_threads() {
    let pr = PrRef {
        repo: "github/github-mcp-server".into(),
        number: 3937,
    };
    let snap = gh::parse_snapshot(&pr, &fixture("gh-comments.json")).unwrap();
    // One conversation comment, one review with text (the approval has
    // none), and the only thread is resolved.
    let kinds: Vec<_> = snap
        .comments
        .iter()
        .map(|c| (c.kind, c.author.as_str(), c.is_bot))
        .collect();
    assert_eq!(
        kinds,
        [
            (CommentKind::Conversation, "SamMorrowDrums", false),
            (CommentKind::Review, "copilot-pull-request-reviewer", true),
        ]
    );
    let first = &snap.comments[0];
    assert_eq!(first.id, first.url);
    assert!(first.url.ends_with("#issuecomment-7135576904"));

    let mut reply = fixture_json("gh-comments.json");
    reply["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"][0]["isResolved"] =
        json!(false);
    let open = gh::parse_snapshot(&pr, &reply.to_string()).unwrap();
    let threads: Vec<_> = open
        .comments
        .iter()
        .filter(|c| c.kind == CommentKind::ReviewThread)
        .map(|c| c.author.as_str())
        .collect();
    assert_eq!(threads, ["obvioussean", "cagesellchen"]);
}

#[test]
fn gh_missing_pr_is_not_found() {
    let reply = r#"{"data":{"repository":{"pullRequest":null}},"errors":[{"type":"NOT_FOUND"}]}"#;
    assert_eq!(
        gh::parse_snapshot(&haruspex(999999), reply),
        Err(PrError::NotFound)
    );
}

// ── gh calls ────────────────────────────────────────────────────────────

const SIGNED_OUT: &str = "To get started with GitHub CLI, please run:  gh auth login\n\
     Alternatively, populate the GH_TOKEN environment variable with a GitHub API authentication token.";

fn repo_json(push: bool, squash: bool, merge: bool, rebase: bool) -> String {
    json!({
        "permissions": { "push": push },
        "allow_squash_merge": squash,
        "allow_merge_commit": merge,
        "allow_rebase_merge": rebase
    })
    .to_string()
}

#[tokio::test]
async fn gh_signed_out_is_signed_out() {
    let fake = FakeGh::installed().reply(&["api", "user"], 4, "", SIGNED_OUT);
    assert_eq!(
        gh::access(&fake, "tmac1973/haruspex").await,
        Err(PrError::SignedOut)
    );
}

#[tokio::test]
async fn gh_error_keeps_githubs_last_line() {
    let fake = FakeGh::installed().reply(
        &["pr", "merge"],
        1,
        "",
        "GraphQL: Pull request Pull request is in clean status (enablePullRequestAutoMerge)",
    );
    let mut snap = gh::parse_snapshot(&haruspex(1402), &fixture("gh-open.json")).unwrap();
    snap.merge_queue_base = true;
    let err = gh::set_auto_merge(&fake, &snap, true).await.unwrap_err();
    assert_eq!(
        err,
        PrError::Github(
            "Pull request Pull request is in clean status (enablePullRequestAutoMerge)".into()
        )
    );
}

#[tokio::test]
async fn gh_access_reads_login_and_push() {
    let fake = FakeGh::installed()
        .ok(&["api", "user"], r#"{"login":"tmac1973"}"#)
        .ok(
            &["api", "repos/tmac1973/haruspex"],
            &repo_json(true, true, true, true),
        );
    let access = gh::access(&fake, "tmac1973/haruspex").await.unwrap();
    assert_eq!(
        access,
        PrAccess {
            login: "tmac1973".into(),
            can_push: true,
            via: PrVia::Gh
        }
    );
}

#[tokio::test]
async fn gh_find_for_branch() {
    let none = FakeGh::installed().ok(&["pr", "list"], "[]");
    assert_eq!(
        gh::find_for_branch(&none, "tmac1973/haruspex", "x").await,
        Ok(None)
    );
    let one = FakeGh::installed().ok(
        &["pr", "list"],
        r#"[{"number":1402,"url":"https://github.com/tmac1973/haruspex/pull/1402"}]"#,
    );
    let found = gh::find_for_branch(&one, "tmac1973/Haruspex", "release")
        .await
        .unwrap();
    assert_eq!(
        found,
        Some(FoundPr {
            pr: haruspex(1402),
            url: "https://github.com/tmac1973/haruspex/pull/1402".into()
        })
    );
    assert_eq!(
        one.calls()[0],
        [
            "pr",
            "list",
            "--repo",
            "tmac1973/Haruspex",
            "--head",
            "release",
            "--state",
            "open",
            "--json",
            "number,url",
            "--limit",
            "1"
        ]
    );
}

#[tokio::test]
async fn gh_failed_log_is_cut() {
    let log: String = (1..=500).map(|i| format!("line {i}\n")).collect();
    let fake = FakeGh::installed().ok(&["run", "view"], &log);
    let tail = gh::failed_log(&fake, "tmac1973/haruspex", 7).await.unwrap();
    assert!(tail.starts_with("line 301\n") && tail.ends_with("line 500"));
    assert_eq!(
        fake.calls()[0],
        [
            "run",
            "view",
            "--repo",
            "tmac1973/haruspex",
            "--job",
            "7",
            "--log-failed"
        ]
    );
}

/// A finished check run of the workflow `workflow`'s run `run`.
fn check_run(id: u64, name: &str, run: u64, workflow: &str, conclusion: &str) -> Value {
    json!({
        "__typename": "CheckRun", "name": name, "status": "COMPLETED",
        "conclusion": conclusion, "detailsUrl": null, "databaseId": id,
        "isRequired": false,
        "checkSuite": { "app": { "slug": "github-actions" }, "workflowRun": {
            "databaseId": run, "event": "pull_request",
            "workflow": { "databaseId": workflow.len(), "name": workflow }
        } }
    })
}

fn states(snap: &PrSnapshot) -> Vec<(&str, CheckState)> {
    snap.checks
        .iter()
        .map(|c| (c.name.as_str(), c.state))
        .collect()
}

#[test]
fn gh_two_workflows_jobs_of_one_name_both_count() {
    let snap = gh_snapshot_with("gh-open.json", 1402, |pr| {
        *contexts(pr) = vec![
            check_run(1, "build", 10, "CI", "FAILURE"),
            check_run(2, "build", 20, "Docs", "SUCCESS"),
            check_run(3, "test", 10, "CI", "SUCCESS"),
        ];
    });
    assert_eq!(
        states(&snap),
        [
            ("CI / build", CheckState::Failure),
            ("Docs / build", CheckState::Success),
            ("test", CheckState::Success)
        ]
    );
}

#[test]
fn gh_a_new_run_of_the_same_workflow_replaces_the_old_one() {
    let snap = gh_snapshot_with("gh-open.json", 1402, |pr| {
        *contexts(pr) = vec![
            check_run(1, "build", 10, "CI", "FAILURE"),
            check_run(2, "build", 11, "CI", "SUCCESS"),
        ];
    });
    assert_eq!(states(&snap), [("build", CheckState::Success)]);
}

#[test]
fn gh_a_workflow_that_runs_for_two_events_reports_each() {
    let snap = gh_snapshot_with("gh-open.json", 1402, |pr| {
        let mut push = check_run(1, "build", 10, "CI", "FAILURE");
        push["checkSuite"]["workflowRun"]["event"] = json!("push");
        *contexts(pr) = vec![push, check_run(2, "build", 11, "CI", "SUCCESS")];
    });
    assert_eq!(
        states(&snap),
        [
            ("CI / build (push)", CheckState::Failure),
            ("CI / build (pull_request)", CheckState::Success)
        ]
    );
}

#[test]
fn checks_that_nothing_tells_apart_still_get_names_of_their_own() {
    let found = |id: &str| FoundCheck {
        id: None,
        source: CheckSource {
            id: id.into(),
            event: String::new(),
            label: "CI".into(),
        },
        check: PrCheck {
            name: "build".into(),
            state: CheckState::Failure,
            required: false,
            run_id: None,
            job_id: None,
            url: None,
        },
    };
    let names: Vec<String> = newest_checks(vec![found("a"), found("b")])
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert_eq!(names, ["CI / build #1", "CI / build #2"]);
}

/// Answers the snapshot query as GitHub does: 100 checks at most, from the
/// cursor on. The head moves after the first page when `moves`.
struct PagedGh {
    checks: Vec<Value>,
    moves: bool,
}

impl GhRunner for PagedGh {
    fn run(&self, args: Vec<String>) -> crate::server_util::BoxFuture<PrResult<GhOutput>> {
        let from: usize = args
            .iter()
            .find_map(|a| a.strip_prefix("cursor="))
            .map_or(0, |c| c.parse().unwrap());
        let to = self.checks.len().min(from + 100);
        let mut reply = fixture_json("gh-open.json");
        let pr = &mut reply["data"]["repository"]["pullRequest"];
        *contexts(pr) = self.checks[from..to].to_vec();
        pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["contexts"]["pageInfo"] =
            json!({ "hasNextPage": to < self.checks.len(), "endCursor": to.to_string() });
        if self.moves && from > 0 {
            pr["headRefOid"] = json!("newer");
        }
        let stdout = reply.to_string();
        Box::pin(async move {
            Ok(GhOutput {
                stdout,
                ..Default::default()
            })
        })
    }

    fn available(&self) -> crate::server_util::BoxFuture<bool> {
        Box::pin(async { true })
    }
}

/// 201 checks: three pages, with the last check failed.
fn matrix() -> Vec<Value> {
    (1..=201)
        .map(|n| {
            let end = if n == 201 { "FAILURE" } else { "SUCCESS" };
            check_run(n, &format!("test ({n})"), 10, "CI", end)
        })
        .collect()
}

#[tokio::test]
async fn gh_reads_every_page_of_checks() {
    let gh = PagedGh {
        checks: matrix(),
        moves: false,
    };
    let snap = gh::snapshot(&gh, &haruspex(1402)).await.unwrap();
    assert_eq!(snap.checks.len(), 201);
    assert_eq!(check(&snap, "test (201)").state, CheckState::Failure);
}

#[tokio::test]
async fn gh_a_push_between_pages_is_an_error_not_a_mix() {
    let gh = PagedGh {
        checks: matrix(),
        moves: true,
    };
    let e = gh::snapshot(&gh, &haruspex(1402)).await.unwrap_err();
    assert!(e.to_string().contains("new push"), "{e}");
}

#[tokio::test]
async fn gh_snapshot_passes_names_as_text() {
    let fake = FakeGh::installed().ok(&["api", "graphql"], &fixture("gh-open.json"));
    gh::snapshot(&fake, &haruspex(1402)).await.unwrap();
    let call = &fake.calls()[0];
    assert_eq!(
        call[..8],
        [
            "api",
            "graphql",
            "-f",
            "owner=tmac1973",
            "-f",
            "name=haruspex",
            "-F",
            "number=1402"
        ]
    );
    assert!(call[9].starts_with("query=query($owner"));
}

async fn auto_merge_call(snap: PrSnapshot, on: bool, allowed: (bool, bool, bool)) -> Vec<String> {
    let fake = FakeGh::installed()
        .ok(
            &["api", "repos/"],
            &repo_json(true, allowed.0, allowed.1, allowed.2),
        )
        .ok(&["pr", "merge"], "")
        .ok(&["api", "graphql"], "{}");
    gh::set_auto_merge(&fake, &snap, on).await.unwrap();
    fake.calls().pop().unwrap()
}

#[tokio::test]
async fn gh_auto_merge_cases() {
    let snap = gh::parse_snapshot(&haruspex(1402), &fixture("gh-open.json")).unwrap();
    let merge = |tail: &[&str]| {
        let mut v = vec!["pr", "merge", "1402", "--repo", "tmac1973/haruspex"];
        v.extend(tail);
        v.into_iter().map(String::from).collect::<Vec<_>>()
    };

    // On, normal base: the repo's first allowed method.
    let call = auto_merge_call(snap.clone(), true, (true, true, true)).await;
    assert_eq!(call, merge(&["--auto", "--squash"]));
    let call = auto_merge_call(snap.clone(), true, (false, false, true)).await;
    assert_eq!(call, merge(&["--auto", "--rebase"]));

    // On, queue base: no method.
    let queued_base = PrSnapshot {
        merge_queue_base: true,
        ..snap.clone()
    };
    let call = auto_merge_call(queued_base.clone(), true, (true, true, true)).await;
    assert_eq!(call, merge(&[]));

    // Off, in the queue: dequeue by node id.
    let in_queue = PrSnapshot {
        is_merge_queue: true,
        ..queued_base
    };
    let call = auto_merge_call(in_queue, false, (true, true, true)).await;
    assert_eq!(call[..2], ["api", "graphql"]);
    assert!(call[3].contains("dequeuePullRequest"));
    assert_eq!(call[5], "id=PR_kwDORzR2oc8AAAABShmebQ");

    // Off, otherwise.
    let call = auto_merge_call(snap, false, (true, true, true)).await;
    assert_eq!(call, merge(&["--disable-auto"]));
}

#[tokio::test]
async fn gh_auto_merge_with_no_method_allowed() {
    let snap = gh::parse_snapshot(&haruspex(1402), &fixture("gh-open.json")).unwrap();
    let fake = FakeGh::installed().ok(&["api", "repos/"], &repo_json(true, false, false, false));
    assert!(matches!(
        gh::set_auto_merge(&fake, &snap, true).await,
        Err(PrError::Github(_))
    ));
}

// ── MCP ─────────────────────────────────────────────────────────────────

fn mcp_replies(get: &str, checks: &str) -> Replies {
    Replies {
        get: fixture(get),
        check_runs: vec![fixture(checks)],
        workflow_runs: vec![],
        status: fixture("mcp-status.json"),
        comments: fixture("mcp-comments.json"),
        reviews: fixture("mcp-reviews.json"),
        review_comments: fixture("mcp-review-threads.json"),
    }
}

#[test]
fn mcp_open_pr_matches_gh() {
    let via_mcp = mcp::parse_snapshot(
        &haruspex(1402),
        &mcp_replies("mcp-get-open.json", "mcp-checks-open.json"),
    )
    .unwrap();
    let via_gh = gh::parse_snapshot(&haruspex(1402), &fixture("gh-open.json")).unwrap();
    assert_eq!(via_mcp.state, PrState::Open);
    assert_eq!(via_mcp.url, via_gh.url);
    assert_eq!(via_mcp.title, via_gh.title);
    assert_eq!(via_mcp.head_branch, via_gh.head_branch);
    assert_eq!(via_mcp.head_sha, via_gh.head_sha);
    assert_eq!(via_mcp.base_branch, via_gh.base_branch);
    // `blocked`: no conflict, waiting on checks.
    assert_eq!(via_mcp.mergeable, Mergeable::Clean);
    assert_eq!(via_mcp.author, "haruspex-release");
    assert_eq!(via_mcp.node_id, "");
    let mut mcp_names: Vec<_> = via_mcp.checks.iter().map(|c| c.name.clone()).collect();
    let mut gh_names: Vec<_> = via_gh.checks.iter().map(|c| c.name.clone()).collect();
    mcp_names.sort();
    gh_names.sort();
    assert_eq!(mcp_names, gh_names);
    for c in &via_mcp.checks {
        let g = check(&via_gh, &c.name);
        assert_eq!((c.run_id, c.job_id), (g.run_id, g.job_id), "{}", c.name);
        assert!(!c.required);
    }
}

#[test]
fn mcp_merged_pr() {
    let snap = mcp::parse_snapshot(
        &haruspex(1380),
        &mcp_replies("mcp-get-merged.json", "mcp-checks-merged.json"),
    )
    .unwrap();
    assert_eq!(snap.state, PrState::Merged);
    assert_eq!(snap.mergeable, Mergeable::Unknown);
    let guide = check(&snap, "guide");
    assert_eq!(guide.state, CheckState::Success, "the re-run wins");
    assert_eq!(guide.job_id, Some(140811608618));
}

#[test]
fn mcp_conflict_and_failures() {
    let mut get = fixture_json("mcp-get-open.json");
    get["mergeable_state"] = json!("dirty");
    let mut runs = fixture_json("mcp-checks-open.json");
    for c in runs["check_runs"].as_array_mut().unwrap() {
        if c["name"] == "backend" {
            c["status"] = json!("completed");
            c["conclusion"] = json!("failure");
        }
    }
    let mut replies = mcp_replies("mcp-get-open.json", "mcp-checks-open.json");
    replies.get = get.to_string();
    replies.check_runs = vec![runs.to_string()];
    let snap = mcp::parse_snapshot(&haruspex(1402), &replies).unwrap();
    assert_eq!(snap.mergeable, Mergeable::Conflicting);
    assert_eq!(check(&snap, "backend").state, CheckState::Failure);
}

#[test]
fn mcp_comments_reviews_and_threads() {
    let snap = mcp::parse_snapshot(
        &haruspex(1402),
        &mcp_replies("mcp-get-open.json", "mcp-checks-open.json"),
    )
    .unwrap();
    let kinds: Vec<_> = snap
        .comments
        .iter()
        .map(|c| (c.kind, c.author.as_str(), c.is_bot))
        .collect();
    // REST spells the bot `copilot-pull-request-reviewer[bot]`; GraphQL
    // doesn't, and the two must agree.
    assert_eq!(
        kinds,
        [
            (CommentKind::Conversation, "SamMorrowDrums", false),
            (CommentKind::Review, "copilot-pull-request-reviewer", true),
        ]
    );
    assert!(snap.comments[0].url.ends_with("#issuecomment-7135576904"));

    let mut threads = fixture_json("mcp-review-threads.json");
    threads["review_threads"][0]["is_resolved"] = json!(false);
    let mut replies = mcp_replies("mcp-get-open.json", "mcp-checks-open.json");
    replies.review_comments = threads.to_string();
    let open = mcp::parse_snapshot(&haruspex(1402), &replies).unwrap();
    let authors: Vec<_> = open
        .comments
        .iter()
        .filter(|c| c.kind == CommentKind::ReviewThread)
        .map(|c| (c.author.as_str(), c.id.contains("#discussion_r")))
        .collect();
    assert_eq!(authors, [("obvioussean", true), ("cagesellchen", true)]);
}

#[tokio::test]
async fn mcp_access_pushes_only_on_its_own_pr() {
    let fake = FakeMcp::ready().ok("get_me", &fixture("mcp-me.json"));
    let own = mcp::access(&fake, Some("tmac1973")).await.unwrap();
    assert_eq!(
        own,
        PrAccess {
            login: "tmac1973".into(),
            can_push: true,
            via: PrVia::Mcp
        }
    );
    assert!(
        !mcp::access(&fake, Some("haruspex-release[bot]"))
            .await
            .unwrap()
            .can_push
    );
    assert!(!mcp::access(&fake, None).await.unwrap().can_push);
}

#[tokio::test]
async fn mcp_find_for_branch_uses_owner_head() {
    let fake = FakeMcp::ready().ok("list_pull_requests", &fixture("mcp-list.json"));
    let found = mcp::find_for_branch(&fake, "tmac1973/haruspex", "release")
        .await
        .unwrap();
    assert_eq!(found.unwrap().pr, haruspex(1402));
    let (_, args) = fake.calls.lock().unwrap()[0].clone();
    assert_eq!(args["head"], "tmac1973:release");
    assert_eq!(args["state"], "open");
}

#[tokio::test]
async fn mcp_snapshot_reads_every_method() {
    let fake = FakeMcp::ready()
        .ok("pull_request_read:get", &fixture("mcp-get-open.json"))
        .ok(
            "pull_request_read:get_check_runs",
            &fixture("mcp-checks-open.json"),
        )
        .ok("pull_request_read:get_status", &fixture("mcp-status.json"))
        .ok(
            "pull_request_read:get_comments",
            &fixture("mcp-comments.json"),
        )
        .ok(
            "pull_request_read:get_reviews",
            &fixture("mcp-reviews.json"),
        )
        .ok(
            "pull_request_read:get_review_comments",
            &fixture("mcp-review-threads.json"),
        );
    let snap = mcp::snapshot(&fake, &haruspex(1402)).await.unwrap();
    assert_eq!(snap.state, PrState::Open);
    let calls = fake.calls.lock().unwrap();
    assert_eq!(calls.len(), 6);
    assert!(calls
        .iter()
        .all(|(_, a)| a["pullNumber"] == 1402 && a["perPage"] == 100));
}

/// The MCP server with `runs` as the PR's checks, 100 a page, and each
/// Actions run's workflow by `workflows` (none: it has no `actions_get`).
struct PagedMcp {
    rest: FakeMcp,
    runs: Vec<Value>,
    workflows: Vec<(u64, &'static str)>,
}

impl PagedMcp {
    fn new(runs: Vec<Value>, workflows: Vec<(u64, &'static str)>) -> Self {
        let rest = FakeMcp::ready()
            .ok("pull_request_read:get", &fixture("mcp-get-open.json"))
            .ok("pull_request_read:get_status", &fixture("mcp-status.json"))
            .ok("pull_request_read:get_comments", "[]")
            .ok("pull_request_read:get_reviews", "[]")
            .ok("pull_request_read:get_review_comments", "{}");
        Self {
            rest,
            runs,
            workflows,
        }
    }
}

impl McpCall for PagedMcp {
    fn call(&self, tool: String, args: Value) -> crate::server_util::BoxFuture<PrResult<String>> {
        let reply = match args["method"].as_str() {
            Some("get_check_runs") => {
                let from = (args["page"].as_u64().unwrap() as usize - 1) * 100;
                let to = self.runs.len().min(from + 100);
                json!({ "total_count": self.runs.len(), "check_runs": self.runs[from..to] })
            }
            Some("get_workflow_run") => {
                let run: u64 = args["resource_id"].as_str().unwrap().parse().unwrap();
                match self.workflows.iter().find(|(id, _)| *id == run) {
                    Some((_, name)) => json!({
                        "id": run, "name": name, "workflow_id": name.len(),
                        "event": "pull_request"
                    }),
                    None => return Box::pin(async { Err(PrError::Github("no tool".into())) }),
                }
            }
            _ => return self.rest.call(tool, args),
        };
        Box::pin(async move { Ok(reply.to_string()) })
    }

    fn ready(&self) -> crate::server_util::BoxFuture<bool> {
        Box::pin(async { true })
    }
}

fn mcp_run(id: u64, name: &str, run: u64, conclusion: &str) -> Value {
    json!({
        "id": id, "name": name, "status": "completed", "conclusion": conclusion,
        "html_url": format!("https://github.com/o/n/actions/runs/{run}/job/{id}")
    })
}

#[tokio::test]
async fn mcp_reads_every_page_of_checks() {
    let runs = (1..=101)
        .map(|n| {
            let end = if n == 101 { "failure" } else { "success" };
            mcp_run(n, &format!("test ({n})"), 10, end)
        })
        .collect();
    let mcp = PagedMcp::new(runs, vec![]);
    let snap = mcp::snapshot(&mcp, &haruspex(1402)).await.unwrap();
    assert_eq!(snap.checks.len(), 101);
    assert_eq!(check(&snap, "test (101)").state, CheckState::Failure);
}

#[tokio::test]
async fn mcp_asks_for_the_workflows_when_a_newer_check_would_hide_a_failure() {
    let runs = || {
        vec![
            mcp_run(1, "build", 10, "failure"),
            mcp_run(2, "build", 20, "success"),
        ]
    };
    let read = |workflows| async move {
        let mcp = PagedMcp::new(runs(), workflows);
        mcp::snapshot(&mcp, &haruspex(1402)).await.unwrap()
    };
    let two = read(vec![(10, "CI"), (20, "Docs")]).await;
    assert_eq!(
        states(&two),
        [
            ("CI / build", CheckState::Failure),
            ("Docs / build", CheckState::Success)
        ]
    );
    // One workflow run again, and a server without the tool: the newest.
    for workflows in [vec![(10, "CI"), (20, "CI")], vec![(10, "CI")], vec![]] {
        let one = read(workflows).await;
        assert_eq!(states(&one), [("build", CheckState::Success)]);
    }
}

#[test]
fn mcp_statuses_it_does_not_list_still_count() {
    let mut replies = mcp_replies("mcp-get-open.json", "mcp-checks-open.json");
    replies.status = json!({
        "state": "failure", "total_count": 31,
        "statuses": [{ "context": "lint", "state": "success", "target_url": null }]
    })
    .to_string();
    let snap = mcp::parse_snapshot(&haruspex(1402), &replies).unwrap();
    assert_eq!(check(&snap, "lint").state, CheckState::Success);
    let rest = check(&snap, "all commit statuses");
    assert_eq!(rest.state, CheckState::Failure);
}

#[tokio::test]
async fn mcp_failed_log_is_cut() {
    let fake = FakeMcp::ready().ok("get_job_logs", &fixture("mcp-job-log.json"));
    let log = mcp::failed_log(&fake, "tmac1973/haruspex", Some(46090987055), 140811560931)
        .await
        .unwrap();
    assert!(log.contains("Node.js 24"));
    let (_, args) = fake.calls.lock().unwrap()[0].clone();
    assert_eq!(args["job_id"], 140811560931u64);
    assert_eq!(args["run_id"], 46090987055u64);
    assert_eq!(args["return_content"], true);
}

// ── Choosing a backend ──────────────────────────────────────────────────

fn client(gh: FakeGh, mcp: Option<FakeMcp>) -> PrClient {
    PrClient::new(Arc::new(gh), mcp.map(|m| Arc::new(m) as Arc<dyn McpCall>))
}

fn signed_in() -> FakeGh {
    FakeGh::installed()
        .ok(&["api", "user"], r#"{"login":"tmac1973"}"#)
        .ok(&["api", "repos/"], &repo_json(true, true, true, true))
}

#[tokio::test]
async fn via_prefers_gh_then_mcp() {
    let repo = || "tmac1973/haruspex".to_string();
    assert_eq!(
        client(signed_in(), Some(FakeMcp::ready()))
            .via(repo())
            .await,
        Ok(PrVia::Gh)
    );

    let not_installed = FakeGh::default();
    assert_eq!(
        client(not_installed, Some(FakeMcp::ready()))
            .via(repo())
            .await,
        Ok(PrVia::Mcp)
    );

    let signed_out = FakeGh::installed().reply(&["api", "user"], 4, "", SIGNED_OUT);
    assert_eq!(
        client(signed_out, Some(FakeMcp::ready())).via(repo()).await,
        Ok(PrVia::Mcp)
    );

    assert_eq!(
        client(FakeGh::default(), Some(FakeMcp::default()))
            .via(repo())
            .await,
        Err(PrError::Unavailable),
        "a server that isn't running"
    );
    assert_eq!(
        client(FakeGh::default(), None).via(repo()).await,
        Err(PrError::Unavailable)
    );
}

#[tokio::test]
async fn mcp_cannot_auto_merge() {
    let snap = gh::parse_snapshot(&haruspex(1402), &fixture("gh-open.json")).unwrap();
    let c = client(FakeGh::default(), Some(FakeMcp::ready()));
    assert_eq!(
        c.set_auto_merge(PrVia::Mcp, snap, true).await,
        Err(PrError::NeedsGh)
    );
}

#[tokio::test]
async fn mcp_call_without_a_server_is_unavailable() {
    let c = client(FakeGh::default(), None);
    assert_eq!(
        c.snapshot(PrVia::Mcp, haruspex(1)).await,
        Err(PrError::Unavailable)
    );
}

// ── Helpers ─────────────────────────────────────────────────────────────

#[test]
fn choose_method_in_order() {
    for bits in 0..8u8 {
        let allowed = AllowedMethods {
            squash: bits & 1 != 0,
            merge: bits & 2 != 0,
            rebase: bits & 4 != 0,
        };
        let want = if allowed.squash {
            Some(MergeMethod::Squash)
        } else if allowed.merge {
            Some(MergeMethod::Merge)
        } else if allowed.rebase {
            Some(MergeMethod::Rebase)
        } else {
            None
        };
        assert_eq!(choose_method(allowed), want, "{allowed:?}");
    }
}

#[test]
fn parse_pr_url_accepts_pull_urls_only() {
    for url in [
        "https://github.com/tmac1973/haruspex/pull/1402",
        " https://github.com/TMac1973/Haruspex/pull/1402 ",
        "https://github.com/tmac1973/haruspex/pull/1402/files",
        "https://github.com/tmac1973/haruspex/pull/1402?w=1",
        "https://github.com/tmac1973/haruspex/pull/1402#issuecomment-1",
    ] {
        assert_eq!(parse_pr_url(url), Some(haruspex(1402)), "{url}");
    }
    for url in [
        "https://github.com/tmac1973/haruspex/issues/1402",
        "https://github.com/tmac1973/haruspex/pull/",
        "https://github.com/tmac1973/haruspex/pull/12ab",
        "https://github.example.com/o/n/pull/1",
        "http://github.com/o/n/pull/1",
        "https://github.com/o/pull/1",
        "github.com/o/n/pull/1",
    ] {
        assert_eq!(parse_pr_url(url), None, "{url}");
    }
}

#[test]
fn cut_log_keeps_the_end() {
    assert_eq!(cut_log("a\nb\n"), "a\nb");
    let long: String = (1..=300).map(|i| format!("{i}\n")).collect();
    let cut = cut_log(&long);
    assert_eq!(cut.lines().count(), LOG_LINES);
    assert!(cut.ends_with("300"));
    let wide = "é".repeat(LOG_BYTES);
    let cut = cut_log(&wide);
    assert!(cut.len() <= LOG_BYTES && cut.chars().all(|c| c == 'é'));
}

#[test]
fn cut_log_keeps_failures_above_a_long_passing_tail() {
    // #1453: node:test prints each failure where it happens and only a count
    // at the end, so the end alone was 4 KB of "ok" and "# fail 4".
    let mut log = String::new();
    for i in 1..=60 {
        log.push_str(&format!("ok {i} - passes {i}\n"));
    }
    log.push_str("not ok 61 - a miss is not a revealed letter\n");
    log.push_str("  ---\n  error: 'Expected values to be strictly equal'\n  expected: 'playing'\n  actual: 'won'\n  ...\n");
    for i in 62..=400 {
        log.push_str(&format!(
            "ok {i} - passes {i} with a longer name to fill the log\n"
        ));
    }
    log.push_str("# pass 399\n# fail 1\n##[error]Process completed with exit code 1.\n");
    let cut = cut_log(&log);
    assert!(cut.len() <= LOG_BYTES, "{}", cut.len());
    assert!(
        cut.contains("not ok 61 - a miss is not a revealed letter"),
        "{cut}"
    );
    assert!(cut.contains("actual: 'won'"), "{cut}");
    assert!(cut.contains("lines left out"), "{cut}");
    assert!(
        cut.ends_with("##[error]Process completed with exit code 1."),
        "{cut}"
    );
    assert!(!cut.contains("ok 1 - passes 1\n"), "{cut}");
}

#[test]
fn cut_log_with_no_failure_lines_keeps_the_end() {
    let long: String = (1..=300).map(|i| format!("step {i}\n")).collect();
    let cut = cut_log(&long);
    assert_eq!(cut.lines().count(), LOG_LINES);
    assert!(cut.ends_with("step 300"));
}

#[test]
fn run_and_job_from_urls() {
    assert_eq!(
        run_and_job("https://github.com/o/n/actions/runs/46090987055/job/140811560931"),
        (Some(46090987055), Some(140811560931))
    );
    assert_eq!(
        run_and_job("https://github.com/o/n/actions/runs/5/job/6?pr=1"),
        (Some(5), Some(6))
    );
    assert_eq!(run_and_job("https://ci.example/build/1"), (None, None));
}

#[test]
fn errors_read_as_one_sentence() {
    for e in [
        PrError::SignedOut,
        PrError::Unavailable,
        PrError::NeedsGh,
        PrError::NotFound,
        PrError::WrongRepo,
    ] {
        let text = e.to_string();
        assert!(
            text.ends_with('.') && text.matches(". ").count() == 0,
            "{text}"
        );
    }
}

/// By hand, against GitHub: `cargo test github_pr::tests::live -- --ignored`
/// with `HARUSPEX_LIVE_PR` set to a PR URL. Reads it through `gh`, and
/// through github-mcp-server when `HARUSPEX_GITHUB_MCP` names its binary and
/// `GITHUB_PERSONAL_ACCESS_TOKEN` is set. Prints both snapshots.
#[tokio::test]
#[ignore]
async fn live() {
    let url = std::env::var("HARUSPEX_LIVE_PR").expect("HARUSPEX_LIVE_PR");
    let pr = parse_pr_url(&url).expect("a PR URL");
    let real = gh::PlaceRunner::new(Place::Host);
    let snap = gh::snapshot(&real, &pr).await.unwrap();
    eprintln!("gh: {snap:#?}");
    if let Ok(bin) = std::env::var("HARUSPEX_GITHUB_MCP") {
        let stdio = live_mcp::Stdio::start(&bin).await;
        let snap = mcp::snapshot(&stdio, &pr).await.unwrap();
        eprintln!("mcp: {snap:#?}");
    }
}

/// A bare stdio MCP client for [`live`]: initialize, then one `tools/call`
/// per request, in order.
mod live_mcp {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::sync::Mutex as AsyncMutex;

    pub struct Stdio {
        io: AsyncMutex<(
            tokio::process::ChildStdin,
            BufReader<tokio::process::ChildStdout>,
            u64,
        )>,
        _child: tokio::process::Child,
    }

    impl Stdio {
        pub async fn start(bin: &str) -> Arc<Self> {
            let mut child = tokio::process::Command::new(bin)
                .args(["stdio", "--toolsets", "all"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let me = Arc::new(Self {
                io: AsyncMutex::new((
                    child.stdin.take().unwrap(),
                    BufReader::new(child.stdout.take().unwrap()),
                    0,
                )),
                _child: child,
            });
            me.request(
                "initialize",
                json!({"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"live","version":"1"}}),
            )
            .await;
            let mut io = me.io.lock().await;
            io.0.write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n")
                .await
                .unwrap();
            drop(io);
            me
        }

        async fn request(&self, method: &str, params: Value) -> Value {
            let mut io = self.io.lock().await;
            io.2 += 1;
            let id = io.2;
            let line = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
            io.0.write_all(format!("{line}\n").as_bytes())
                .await
                .unwrap();
            loop {
                let mut buf = String::new();
                io.1.read_line(&mut buf).await.unwrap();
                let msg: Value = serde_json::from_str(&buf).unwrap();
                if msg["id"] == id {
                    return msg["result"].clone();
                }
            }
        }
    }

    impl McpCall for Arc<Stdio> {
        fn call(
            &self,
            tool: String,
            args: Value,
        ) -> crate::server_util::BoxFuture<PrResult<String>> {
            let me = self.clone();
            Box::pin(async move {
                let r = me
                    .request("tools/call", json!({"name": tool, "arguments": args}))
                    .await;
                Ok(r["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c["text"].as_str())
                    .collect())
            })
        }

        fn ready(&self) -> crate::server_util::BoxFuture<bool> {
            Box::pin(async { true })
        }
    }
}
