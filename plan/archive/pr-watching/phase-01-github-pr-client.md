# Phase 01 — GitHub PR client in Rust

**Depends on:** nothing · **Enables:** every later phase. Phase 02 stores what
this client reads, phase 03 polls with it, phase 06 sets auto-merge with it,
and phase 07 reads failure logs with it.

## As built

Building it changed these points. Where they disagree with the steps below,
this section wins, and the later phases follow it.

- **No async-trait.** `PrApi`, `GhRunner` and `McpCall` return
  `crate::server_util::BoxFuture`, as the owner and remote servers do. The
  crate has no async-trait dependency, and this adds none.
- **The factory takes a `PrTarget`.** It is `Fn(PrTarget) -> Arc<dyn PrApi>`,
  where `PrTarget { place, mcp_server: Option<String> }`. There is no
  folder: every `gh` call names the repo, so `gh` doesn't need one. Rust
  doesn't know which configured MCP server is the GitHub one, because that
  lives in the frontend's settings. So the frontend passes the server's id
  (from `githubServer()`), and phase 02 stores it in the row as
  `mcp_server_id TEXT` beside `via`. The watcher reads it from there.
- **Merge-queue base.** This uses `PullRequest.isMergeQueueEnabled`, not
  `mergeQueue(branch:)`: one field in the same query.
- **One check per name.** A re-run adds a second check run with the same
  name. Only the newest (highest id) counts. Without this, a Guide run
  cancelled by labelling a PR would read as a failure.
- **Comment ids are URLs.** The two backends' own ids differ (GraphQL node
  ids, REST numbers, and none at all for MCP review-thread comments). The
  URL is the same from both, so switching backends doesn't re-raise old
  comments. Resolved review threads are left out on both paths.
- **MCP reply shapes.** `mergeable_state` gives the conflict state (`dirty`
  means conflicting). Check runs have no run id, so it is read from the
  job URL. Bot logins carry `[bot]`, which is removed so the two backends
  agree. Lists are one page of 100.

## Goal

Add one Rust module that answers every PR question the feature asks, through
`gh` first and the GitHub MCP server second. It has no UI and no storage. It
ships as a library with unit tests over recorded `gh` and MCP replies, so the
later phases build on a client that is already known to parse GitHub correctly.

## Files touched

- `src-tauri/src/code_tools/github_pr/mod.rs` — new. Public types and the
  `PrClient` facade that picks a backend.
- `src-tauri/src/code_tools/github_pr/gh.rs` — new. Runs `gh` at a `Place`
  and parses its JSON.
- `src-tauri/src/code_tools/github_pr/mcp.rs` — new. Calls the GitHub MCP
  server through `McpSupervisor::call_tool` and parses its replies.
- `src-tauri/src/code_tools/github_pr/fixtures/` — new. Recorded `gh` and MCP
  JSON replies for the tests.
- `src-tauri/src/code_tools/mod.rs` — add `pub mod github_pr;`.
- `src-tauri/Cargo.toml` — add `async-trait` if it is not already a
  dependency.
- `src-tauri/src/code_tools/git.rs` — make `Place::command` reusable for
  another program: add `Place::program(&self, program: &str, dir: &str)` that
  builds `program` at the place (host or `wsl.exe` in the distro), with the
  same environment rules. `Place::command` calls it with `"git"`.
- `src-tauri/src/code_tools/checkout.rs` — make `github_repo` `pub(crate)` so
  the client can parse `origin`.

## Steps

1. **Types** (`mod.rs`), all `Serialize`, `Deserialize` and `#[ts(export)]`:
   - `PrRef { repo: String /* owner/name, lowercase */, number: u64 }`.
   - `PrVia` = `Gh | Mcp`.
   - `CheckState` = `Pending | Success | Failure` (Failure covers GitHub's
     `FAILURE`, `TIMED_OUT`, `ACTION_REQUIRED`, `STARTUP_FAILURE` and
     `CANCELLED`; `SKIPPED` and `NEUTRAL` count as Success).
   - `PrCheck { name, state: CheckState, required: bool, run_id: Option<u64>,
     job_id: Option<u64>, url: Option<String> }`.
   - `PrComment { id: String, author: String, is_bot: bool, body: String,
     url: String, created_at: String, kind: CommentKind }`, where
     `CommentKind` = `Conversation | Review | ReviewThread`.
   - `PrSnapshot { pr: PrRef, node_id /* GraphQL id; empty on the MCP path */, url, title, state: Open | Merged | Closed,
     head_branch, head_sha, base_branch, mergeable: Mergeable /* Clean |
     Conflicting | Unknown */, checks: Vec<PrCheck>, comments: Vec<PrComment>,
     auto_merge_enabled: bool, is_merge_queue: bool, author: String,
     merge_queue_base: bool, fetched_at: String }`. `is_merge_queue` says
     the PR is queued now; `merge_queue_base` says its base branch merges
     through a queue.
   - `PrAccess { login: String, can_push: bool, via: PrVia }`.
   - `MergeMethod` = `Squash | Merge | Rebase`.
2. **Running `gh`** (`gh.rs`). Each call is
   `place.program("gh", dir)` with `GH_PROMPT_DISABLED=1`, `NO_COLOR=1` and
   `GH_NO_UPDATE_NOTIFIER=1`, a 30 s timeout, and stdout parsed as JSON. Every
   call passes `--repo owner/name` (or `repos/owner/name` for `gh api`), so the
   working folder only sets where `gh` runs.
   - `gh_available(place)`: `gh --version` succeeds. Cached per place, like
     `Place::available`.
   - `access(place, dir, repo)`: `gh api user --jq .login` and
     `gh api repos/{repo} --jq .permissions.push`. A signed-out `gh` (exit 4,
     or "gh auth login" on stderr) returns `Err(PrError::SignedOut)`.
   - `find_for_branch(place, dir, repo, branch)`:
     `gh pr list --repo R --head BRANCH --state open --json number,url --limit 1`.
   - `snapshot(place, dir, pr)`: one `gh api graphql` query for the PR: state,
     `id` (the node id), title, url, author, head and base refs, head oid, `mergeable`,
     `autoMergeRequest`, `isInMergeQueue`, the repository's
     `mergeQueue(branch: <base>) { id }` (non-null sets `merge_queue_base`),
     the head commit's
     `statusCheckRollup.contexts` (CheckRun name, conclusion, status,
     `isRequired(pullRequestNumber:)`, details URL, and the run and job ids
     taken from the CheckRun's `databaseId` and its `checkSuite.workflowRun`),
     the last 50 issue comments, the last 50 reviews with a body, and the last
     50 review-thread comments. Each comment's author carries `__typename`;
     `Bot` sets `is_bot`.
   - `failed_log(place, dir, repo, run_id, job_id)`:
     `gh run view RUN --repo R --job JOB --log-failed`. Keep the last 200 lines,
     then cut to the last 8 KB.
   - `allowed_methods(place, dir, repo)`:
     `gh api repos/{repo} --jq '[.allow_squash_merge,.allow_merge_commit,.allow_rebase_merge]'`.
   - `set_auto_merge(place, dir, snap: &PrSnapshot, on)`. The caller passes
     a snapshot it fetched just before (phase 06 does). The four cases:
     - On, normal base: pick the method with `choose_method` (step 4), then
       `gh pr merge N --repo R --auto --squash|--merge|--rebase`.
     - On, `merge_queue_base`: `gh pr merge N --repo R` with no method flag;
       `gh` adds the PR to the queue, which uses its own method.
     - Off, queued (`is_merge_queue`): the GraphQL mutation
       `dequeuePullRequest(input: { id: snap.node_id })` through
       `gh api graphql`.
     - Off, otherwise: `gh pr merge N --repo R --disable-auto`.
3. **Calling the MCP server** (`mcp.rs`). The server id is the catalog's
   `github` entry. If it isn't running and Ready, return
   `Err(PrError::Unavailable)`. Each call goes through
   `McpSupervisor::call_tool` with the tool's JSON arguments, the same way
   `callGitHubTool` does it in `src/lib/home/github.ts`.
   - `access`: `get_me` for the login. `can_push` is `true` only when the PR's
     author equals that login. The MCP server has no permission field to read,
     so this is the rule on this path.
   - `find_for_branch`: `list_pull_requests` with `head: "owner:branch"` and
     `state: "open"`.
   - `snapshot`: `pull_request_read` with the methods `get`, `get_status`,
     `get_check_runs`, `get_comments`, `get_reviews` and
     `get_review_comments`, mapped to the same `PrSnapshot`. `required` is
     `false` for every check on this path, since the REST replies don't carry
     it.
   - `failed_log`: `get_job_logs` with `job_id`, `failed_only: true`,
     `tail_lines: 200`, then cut to 8 KB.
   - `set_auto_merge`: always `Err(PrError::NeedsGh)`.
4. **Pure helpers** in `mod.rs`, each with unit tests:
   - `choose_method(allowed: [bool; 3]) -> Option<MergeMethod>`: Squash, else
     Merge, else Rebase.
   - `parse_pr_url(url) -> Option<PrRef>`: accepts
     `https://github.com/o/n/pull/N` with an optional trailing path, query or
     fragment, and nothing else.
5. **The facade.** A trait `PrApi` (`#[async_trait]`) has one method per
   operation above (`access`, `find_for_branch`, `snapshot`, `failed_log`,
   `allowed_methods`, `set_auto_merge`), each taking a `PrVia`, plus `via`.
   One `PrApi` value serves one place and folder. `PrClient::new(place, dir,
   supervisor)` is the real one and holds both backends.
   - **Factory.** `PrApiFactory = Arc<dyn Fn(Place, String) -> Arc<dyn PrApi>
     + Send + Sync>`. `pr_api_factory(supervisor)` builds the real one,
     which returns `PrClient::new(place, dir, supervisor)`. Phase 02
     registers it in `lib.rs`. Every caller in
     phases 02, 03, 06 and 07 (commands and the watcher) takes the factory
     from Tauri state and calls it with the session's place and folder. Their
     tests manage a factory that returns a fake.
   - **Command runner.** `gh.rs` runs every `gh` call through a `GhRunner`
     trait (`async fn run(&self, args: &[String]) -> Result<GhOutput,
     PrError>`, where `GhOutput` holds the exit code, stdout and stderr). The
     real runner wraps `place.program("gh", dir)` with the environment and
     timeout from step 2. Tests pass a runner that records the arguments and
     returns a fixture. The `gh_available` cache (step 2) sits above the
     runner: it calls the runner once per place with `--version` and keeps
     the answer.
   - **Choosing a backend.** `via(repo)` on a `PrApi` tries `gh` (available,
     then `access` is `Ok`) and falls back to MCP. Every other method takes
     the `PrVia` the caller stored, so one PR stays on one backend until it
     fails with `SignedOut` or `Unavailable`. Then the caller calls `via`
     again.
6. **Errors.** `PrError` = `SignedOut | Unavailable | NeedsGh | NotFound |
   WrongRepo | Github(String) | Io(String)`, converted to `String` at the
   command boundary in later phases. Its `Display` is one sentence for the UI.

## Build gate

From `src-tauri/`: `cargo fmt -- --check`, `cargo clippy --all-targets -- -D
warnings`, `cargo test code_tools::github_pr`. From the repo root: `npm run
check`, then `./scripts/export-ipc-types.sh` with the generated files
committed.

## Test plan

- Fixture tests parse a recorded `gh api graphql` reply for each of: an open PR
  with pending checks; failed and timed-out checks; a conflicting PR; a merged
  PR; a PR with a bot comment, a review and a review-thread comment; a PR in a
  merge queue. Each test asserts the whole `PrSnapshot`.
- The same scenarios as MCP replies map to the same snapshot, apart from
  `required`.
- `choose_method` covers all eight combinations of `allowed`.
- `set_auto_merge` builds the right `gh` arguments for each of its four
  cases (recorded with a fake command runner).
- `parse_pr_url` accepts the forms in step 4 and refuses issue URLs,
  Enterprise hosts and a missing number.
- A signed-out `gh` stderr fixture maps to `SignedOut`.
- By hand, on this repo: a scratch `#[ignore]` test runs `snapshot` against a
  real open PR through `gh`, and again through MCP with `gh` hidden from
  `PATH`.

## Commit

`feat(code): add a GitHub PR client over gh and the GitHub MCP server`

## Rollback

Revert the commit. Nothing calls the module yet, so removing it changes no
behaviour. The `Place::program` refactor is covered by the existing `git.rs`
tests. If they fail, revert that hunk on its own.
