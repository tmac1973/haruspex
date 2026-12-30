//! The `gh` backend: the user's GitHub CLI, run where the session's git runs.
//!
//! Every call names the repository (`--repo`, or `repos/<repo>` for `gh
//! api`), so the folder it runs in doesn't matter. Prompts, colour and the
//! update notice are off: nobody can answer a prompt here, and the output
//! is parsed.

use super::{
    choose_method, cut_log, newest_checks, now_rfc3339, AllowedMethods, CheckSource, CheckState,
    CommentKind, FoundCheck, FoundPr, Mergeable, PrAccess, PrCheck, PrComment, PrError, PrRef,
    PrResult, PrSnapshot, PrState, PrVia,
};
use crate::code::git::Place;
use crate::server_util::BoxFuture;
use crate::sync_util::LockExt;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Long enough for a GraphQL query on a slow link; longer is stuck.
const GH_TIMEOUT: Duration = Duration::from_secs(30);

const GH_ENV: &[&str] = &[
    "GH_PROMPT_DISABLED=1",
    "NO_COLOR=1",
    "GH_NO_UPDATE_NOTIFIER=1",
];

/// `gh`'s exit code when it has no account to use.
const EXIT_AUTH: i32 = 4;

/// What `gh` printed, and how it exited.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GhOutput {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `gh`. The real one runs it at a [`Place`]; tests replay fixtures.
pub trait GhRunner: Send + Sync {
    fn run(&self, args: Vec<String>) -> BoxFuture<PrResult<GhOutput>>;
    /// Is `gh` installed here?
    fn available(&self) -> BoxFuture<bool>;
}

/// `gh` at a place: the host's, or the one inside a WSL distro.
pub struct PlaceRunner {
    place: Place,
}

impl PlaceRunner {
    pub fn new(place: Place) -> Self {
        Self { place }
    }
}

impl GhRunner for PlaceRunner {
    fn run(&self, args: Vec<String>) -> BoxFuture<PrResult<GhOutput>> {
        let place = self.place.clone();
        Box::pin(async move {
            let argv: Vec<&str> = args.iter().map(String::as_str).collect();
            let mut cmd = place.program("gh", &argv, GH_ENV).map_err(PrError::Io)?;
            cmd.stdin(std::process::Stdio::null());
            let out = tokio::time::timeout(GH_TIMEOUT, cmd.output())
                .await
                .map_err(|_| PrError::Io("gh took too long and was stopped.".into()))?
                .map_err(|e| PrError::Io(format!("Couldn't run gh: {e}")))?;
            Ok(GhOutput {
                code: out.status.code().unwrap_or(-1),
                stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
            })
        })
    }

    /// Checked once per place; installing gh means restarting the app, as
    /// for git.
    fn available(&self) -> BoxFuture<bool> {
        static KNOWN: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
        let key = format!("{:?}", self.place);
        let place = self.place.clone();
        Box::pin(async move {
            let cache = KNOWN.get_or_init(Default::default);
            if let Some(&known) = cache.lock_or_recover().get(&key) {
                return known;
            }
            let ok = PlaceRunner { place }
                .run(vec!["--version".into()])
                .await
                .is_ok_and(|o| o.code == 0);
            cache.lock_or_recover().insert(key, ok);
            ok
        })
    }
}

// ── Running ─────────────────────────────────────────────────────────────

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// Run `gh`, and turn a failure into the right [`PrError`].
async fn run_ok(gh: &dyn GhRunner, args: Vec<String>) -> PrResult<String> {
    let out = gh.run(args).await?;
    if out.code == 0 {
        return Ok(out.stdout);
    }
    Err(classify(&out))
}

fn classify(out: &GhOutput) -> PrError {
    let err = out.stderr.as_str();
    if out.code == EXIT_AUTH
        || err.contains("gh auth login")
        || err.contains("HTTP 401")
        || err.contains("Bad credentials")
    {
        return PrError::SignedOut;
    }
    if err.contains("Could not resolve to a PullRequest")
        || err.contains("no pull requests found")
        || err.contains("HTTP 404")
    {
        return PrError::NotFound;
    }
    // The last line is gh's summary; GraphQL errors come first in full.
    let line = err
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("gh failed.");
    PrError::Github(
        line.trim_start_matches("gh: ")
            .trim_start_matches("GraphQL: ")
            .to_string(),
    )
}

async fn run_json<T: serde::de::DeserializeOwned>(
    gh: &dyn GhRunner,
    args: Vec<String>,
) -> PrResult<T> {
    let text = run_ok(gh, args).await?;
    serde_json::from_str(&text).map_err(|e| PrError::Io(format!("Unexpected reply from gh: {e}")))
}

// ── Calls ───────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct User {
    login: String,
}

#[derive(Deserialize, Default)]
struct Permissions {
    #[serde(default)]
    push: bool,
}

/// `repos/<repo>`. The `allow_*` fields come only with push access; when
/// they are missing, GitHub's own answer to the merge says what's allowed.
#[derive(Deserialize, Default)]
struct Repo {
    #[serde(default)]
    permissions: Permissions,
    allow_squash_merge: Option<bool>,
    allow_merge_commit: Option<bool>,
    allow_rebase_merge: Option<bool>,
}

async fn repo(gh: &dyn GhRunner, repo: &str) -> PrResult<Repo> {
    run_json(gh, args(&["api", &format!("repos/{repo}")])).await
}

pub async fn access(gh: &dyn GhRunner, repo_name: &str) -> PrResult<PrAccess> {
    let user: User = run_json(gh, args(&["api", "user"])).await?;
    let repo = repo(gh, repo_name).await?;
    Ok(PrAccess {
        login: user.login,
        can_push: repo.permissions.push,
        via: PrVia::Gh,
    })
}

pub async fn allowed_methods(gh: &dyn GhRunner, repo_name: &str) -> PrResult<AllowedMethods> {
    let r = repo(gh, repo_name).await?;
    Ok(AllowedMethods {
        squash: r.allow_squash_merge.unwrap_or(true),
        merge: r.allow_merge_commit.unwrap_or(true),
        rebase: r.allow_rebase_merge.unwrap_or(true),
    })
}

pub async fn find_for_branch(
    gh: &dyn GhRunner,
    repo: &str,
    branch: &str,
) -> PrResult<Option<FoundPr>> {
    #[derive(Deserialize)]
    struct Listed {
        number: u64,
        url: String,
    }
    let found: Vec<Listed> = run_json(
        gh,
        args(&[
            "pr",
            "list",
            "--repo",
            repo,
            "--head",
            branch,
            "--state",
            "open",
            "--json",
            "number,url",
            "--limit",
            "1",
        ]),
    )
    .await?;
    Ok(found.into_iter().next().map(|l| FoundPr {
        pr: PrRef {
            repo: repo.to_lowercase(),
            number: l.number,
        },
        url: l.url,
    }))
}

pub async fn failed_log(gh: &dyn GhRunner, repo: &str, job_id: u64) -> PrResult<String> {
    let job = job_id.to_string();
    let log = run_ok(
        gh,
        args(&["run", "view", "--repo", repo, "--job", &job, "--log-failed"]),
    )
    .await?;
    Ok(cut_log(&log))
}

pub async fn set_auto_merge(gh: &dyn GhRunner, snap: &PrSnapshot, on: bool) -> PrResult<()> {
    let repo = snap.pr.repo.as_str();
    let number = snap.pr.number.to_string();
    let argv = match (on, snap.merge_queue_base, snap.is_merge_queue) {
        // The queue has its own method; gh queues the PR.
        (true, true, _) => args(&["pr", "merge", &number, "--repo", repo]),
        (true, false, _) => {
            let flag = match choose_method(allowed_methods(gh, repo).await?) {
                Some(super::MergeMethod::Squash) => "--squash",
                Some(super::MergeMethod::Merge) => "--merge",
                Some(super::MergeMethod::Rebase) => "--rebase",
                None => {
                    return Err(PrError::Github(
                        "This repository allows no merge method.".into(),
                    ))
                }
            };
            args(&["pr", "merge", &number, "--repo", repo, "--auto", flag])
        }
        (false, _, true) => args(&[
            "api",
            "graphql",
            "-f",
            "query=mutation($id: ID!) { dequeuePullRequest(input: { id: $id }) { clientMutationId } }",
            "-f",
            &format!("id={}", snap.node_id),
        ]),
        (false, _, false) => args(&["pr", "merge", &number, "--repo", repo, "--disable-auto"]),
    };
    run_ok(gh, argv).await.map(|_| ())
}

// ── The snapshot ────────────────────────────────────────────────────────

/// One query for everything the watcher reads. Comments come as the last 50
/// of each kind; a PR with more has its newest ones here, which are the
/// ones that matter. Checks come 100 at a time, GitHub's limit, from
/// `$cursor` on.
pub const SNAPSHOT_QUERY: &str = r#"query($owner: String!, $name: String!, $number: Int!, $cursor: String) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      id number url title state
      author { login __typename }
      headRefName headRefOid baseRefName mergeable
      autoMergeRequest { enabledAt }
      isInMergeQueue isMergeQueueEnabled
      comments(last: 50) { nodes { author { login __typename } body url createdAt } }
      reviews(last: 50) { nodes { author { login __typename } body url createdAt } }
      reviewThreads(last: 50) { nodes { isResolved comments(last: 20) { nodes { author { login __typename } body url createdAt } } } }
      commits(last: 1) { nodes { commit { oid statusCheckRollup { contexts(first: 100, after: $cursor) { pageInfo { hasNextPage endCursor } nodes {
        __typename
        ... on CheckRun { name status conclusion detailsUrl databaseId isRequired(pullRequestNumber: $number) checkSuite { app { slug } workflowRun { databaseId event workflow { databaseId name } } } }
        ... on StatusContext { context state targetUrl isRequired(pullRequestNumber: $number) }
      } } } } } }
    }
  }
}"#;

pub async fn snapshot(gh: &dyn GhRunner, pr: &PrRef) -> PrResult<PrSnapshot> {
    let mut p = read_page(gh, pr, None).await?;
    while let Some(cursor) = p.next_checks() {
        let more = read_page(gh, pr, Some(&cursor)).await?;
        if more.head_ref_oid != p.head_ref_oid {
            return Err(PrError::Github(
                "The PR got a new push while its checks were read.".into(),
            ));
        }
        p.add_checks(more);
    }
    Ok(build_snapshot(pr, p))
}

/// One [`SNAPSHOT_QUERY`], with the checks after `cursor`.
async fn read_page(gh: &dyn GhRunner, pr: &PrRef, cursor: Option<&str>) -> PrResult<GqlPr> {
    let (owner, name) = pr
        .repo
        .split_once('/')
        .ok_or_else(|| PrError::Io(format!("Not a repository: {}", pr.repo)))?;
    let mut args = vec![
        "api".into(),
        "graphql".into(),
        // `-f` keeps a value as text; `-F` would read a name like `123`
        // as a number, or `@file` as a file. Only the number is typed.
        "-f".into(),
        format!("owner={owner}"),
        "-f".into(),
        format!("name={name}"),
        "-F".into(),
        format!("number={}", pr.number),
        "-f".into(),
        format!("query={SNAPSHOT_QUERY}"),
    ];
    if let Some(cursor) = cursor {
        args.extend(["-f".into(), format!("cursor={cursor}")]);
    }
    parse_page(&run_ok(gh, args).await?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Author {
    login: String,
    #[serde(rename = "__typename")]
    typename: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlComment {
    author: Option<Author>,
    #[serde(default)]
    body: String,
    url: String,
    created_at: String,
}

#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thread {
    is_resolved: bool,
    comments: Nodes<GqlComment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowRun {
    database_id: u64,
    #[serde(default)]
    event: String,
    workflow: Option<Workflow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Workflow {
    database_id: u64,
    name: String,
}

#[derive(Deserialize)]
struct App {
    slug: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckSuite {
    app: Option<App>,
    workflow_run: Option<WorkflowRun>,
}

impl CheckSuite {
    fn source(&self) -> CheckSource {
        let run = self.workflow_run.as_ref();
        if let Some((run, workflow)) = run.and_then(|r| Some((r, r.workflow.as_ref()?))) {
            return CheckSource {
                id: format!("workflow:{}", workflow.database_id),
                event: run.event.clone(),
                label: workflow.name.clone(),
            };
        }
        self.app
            .as_ref()
            .map_or_else(CheckSource::default, |app| CheckSource {
                id: format!("app:{}", app.slug),
                event: String::new(),
                label: app.slug.clone(),
            })
    }
}

#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum Context {
    #[serde(rename_all = "camelCase")]
    CheckRun {
        name: String,
        status: String,
        conclusion: Option<String>,
        details_url: Option<String>,
        database_id: Option<u64>,
        #[serde(default)]
        is_required: bool,
        check_suite: Option<CheckSuite>,
    },
    #[serde(rename_all = "camelCase")]
    StatusContext {
        context: String,
        state: String,
        target_url: Option<String>,
        #[serde(default)]
        is_required: bool,
    },
}

#[derive(Deserialize)]
struct Rollup {
    contexts: Contexts,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Contexts {
    nodes: Vec<Context>,
    page_info: Option<PageInfo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Commit {
    status_check_rollup: Option<Rollup>,
}

#[derive(Deserialize)]
struct CommitNode {
    commit: Commit,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlPr {
    id: String,
    url: String,
    title: String,
    state: String,
    author: Option<Author>,
    head_ref_name: String,
    head_ref_oid: String,
    base_ref_name: String,
    mergeable: String,
    auto_merge_request: Option<Value>,
    #[serde(default)]
    is_in_merge_queue: bool,
    #[serde(default)]
    is_merge_queue_enabled: bool,
    comments: Nodes<GqlComment>,
    reviews: Nodes<GqlComment>,
    review_threads: Nodes<Thread>,
    commits: Nodes<CommitNode>,
}

impl GqlPr {
    fn contexts(&mut self) -> Option<&mut Contexts> {
        let rollup = self
            .commits
            .nodes
            .first_mut()?
            .commit
            .status_check_rollup
            .as_mut()?;
        Some(&mut rollup.contexts)
    }

    /// Where the next page of checks starts, when there is one.
    fn next_checks(&mut self) -> Option<String> {
        let page = self.contexts()?.page_info.as_ref()?;
        page.end_cursor.clone().filter(|_| page.has_next_page)
    }

    /// Add the checks of the page after this one.
    fn add_checks(&mut self, mut more: GqlPr) {
        let Some(have) = self.contexts() else { return };
        match more.contexts() {
            Some(next) => {
                have.nodes.append(&mut next.nodes);
                have.page_info = next.page_info.take();
            }
            None => have.page_info = None,
        }
    }
}

fn check_run_state(status: &str, conclusion: Option<&str>) -> CheckState {
    if status != "COMPLETED" {
        return CheckState::Pending;
    }
    match conclusion.unwrap_or("") {
        "SUCCESS" | "NEUTRAL" | "SKIPPED" | "STALE" => CheckState::Success,
        "" => CheckState::Pending,
        _ => CheckState::Failure,
    }
}

fn status_state(state: &str) -> CheckState {
    match state {
        "SUCCESS" => CheckState::Success,
        "PENDING" | "EXPECTED" => CheckState::Pending,
        _ => CheckState::Failure,
    }
}

fn comment(c: GqlComment, kind: CommentKind) -> PrComment {
    let (author, is_bot) = match c.author {
        Some(a) => (a.login, a.typename == "Bot"),
        None => ("ghost".to_string(), false),
    };
    PrComment {
        id: c.url.clone(),
        author,
        is_bot,
        body: c.body,
        url: c.url,
        created_at: c.created_at,
        kind,
    }
}

#[cfg(test)]
pub fn parse_snapshot(pr: &PrRef, text: &str) -> PrResult<PrSnapshot> {
    parse_page(text).map(|p| build_snapshot(pr, p))
}

fn parse_page(text: &str) -> PrResult<GqlPr> {
    let reply: Value = serde_json::from_str(text)
        .map_err(|e| PrError::Io(format!("Unexpected reply from gh: {e}")))?;
    let node = reply.pointer("/data/repository/pullRequest").cloned();
    let Some(node) = node.filter(|n| !n.is_null()) else {
        return Err(PrError::NotFound);
    };
    serde_json::from_value(node).map_err(|e| PrError::Io(format!("Unexpected reply from gh: {e}")))
}

fn build_snapshot(pr: &PrRef, p: GqlPr) -> PrSnapshot {
    let contexts = p
        .commits
        .nodes
        .into_iter()
        .next()
        .and_then(|n| n.commit.status_check_rollup)
        .map(|r| r.contexts.nodes)
        .unwrap_or_default();
    let checks = newest_checks(
        contexts
            .into_iter()
            .map(|c| match c {
                Context::CheckRun {
                    name,
                    status,
                    conclusion,
                    details_url,
                    database_id,
                    is_required,
                    check_suite,
                } => {
                    let source = check_suite.as_ref().map(CheckSuite::source);
                    let run_id = check_suite
                        .and_then(|s| s.workflow_run)
                        .map(|r| r.database_id);
                    let check = PrCheck {
                        name,
                        state: check_run_state(&status, conclusion.as_deref()),
                        required: is_required,
                        run_id,
                        // An Actions check run's id is its job's.
                        job_id: run_id.and(database_id),
                        url: details_url,
                    };
                    FoundCheck {
                        id: database_id,
                        source: source.unwrap_or_default(),
                        check,
                    }
                }
                Context::StatusContext {
                    context,
                    state,
                    target_url,
                    is_required,
                } => FoundCheck {
                    id: None,
                    source: CheckSource::status(),
                    check: PrCheck {
                        name: context,
                        state: status_state(&state),
                        required: is_required,
                        run_id: None,
                        job_id: None,
                        url: target_url,
                    },
                },
            })
            .collect(),
    );

    let mut comments: Vec<PrComment> = p
        .comments
        .nodes
        .into_iter()
        .map(|c| comment(c, CommentKind::Conversation))
        .collect();
    comments.extend(
        p.reviews
            .nodes
            .into_iter()
            .filter(|c| !c.body.trim().is_empty())
            .map(|c| comment(c, CommentKind::Review)),
    );
    comments.extend(
        p.review_threads
            .nodes
            .into_iter()
            .filter(|t| !t.is_resolved)
            .flat_map(|t| t.comments.nodes)
            .map(|c| comment(c, CommentKind::ReviewThread)),
    );

    PrSnapshot {
        pr: pr.clone(),
        node_id: p.id,
        url: p.url,
        title: p.title,
        state: match p.state.as_str() {
            "MERGED" => PrState::Merged,
            "CLOSED" => PrState::Closed,
            _ => PrState::Open,
        },
        head_branch: p.head_ref_name,
        head_sha: p.head_ref_oid,
        base_branch: p.base_ref_name,
        mergeable: match p.mergeable.as_str() {
            "MERGEABLE" => Mergeable::Clean,
            "CONFLICTING" => Mergeable::Conflicting,
            _ => Mergeable::Unknown,
        },
        checks,
        comments,
        auto_merge_enabled: p.auto_merge_request.is_some_and(|v| !v.is_null()),
        is_merge_queue: p.is_in_merge_queue,
        merge_queue_base: p.is_merge_queue_enabled,
        author: p.author.map_or_else(|| "ghost".into(), |a| a.login),
        fetched_at: now_rfc3339(),
    }
}
