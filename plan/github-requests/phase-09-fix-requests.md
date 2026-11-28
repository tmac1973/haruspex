# Phase 09 — /haruspex fix

**Depends on:** 01, 02 (`openDraftPr`, `pullRequestState`), 03, 04 (the
pipeline it extends), 05 (the card shows its states), 06 (sandbox and probe),
07 (confined runs), 08 (push) · **Enables:** nothing later in this plan

## Goal

`/haruspex fix [notes]` on an issue: Haruspex plans a fix from the thread, runs
a confined autonomous-coding job in a worktree on a `haruspex/issue-<N>`
branch, re-runs the plan's checks itself in the sandbox, pushes the branch when
they pass, opens a draft PR that says `Fixes #<N>`, and comments on the issue
with the link. A second fix while that PR is open adds commits to the same
branch.

## Files touched

- `src/lib/agent/jobs/types/github-requests/definition.ts` —
  `SUPPORTED_VERBS = ['investigate', 'fix']`.
- `src/lib/agent/jobs/types/github-requests/pipeline.ts` — the fix path, its
  resumes, and the worktree sweep.
- `src/lib/agent/jobs/types/github-requests/prompt.ts` — the fix-plan prompt.
- `src/lib/agent/jobs/types/github-requests/fixJob.ts` (new) — makes, reads
  and deletes the chained autonomous-coding job.
- `src/lib/agent/jobs/types/github-requests/checks.ts` (new) — reads the
  plan's Checks block and runs it in the sandbox.
- `src/lib/agent/jobs/types/github-requests/Editor.svelte` — one line when fix
  isn't available, with the probe's reason.
- `docs/guide/github-requests.md`, `docs/guide/home.md` — fix.
- `docs/showcase/code.md` — a card: "Ask Haruspex for a draft PR that fixes an
  issue".
- Tests: `pipeline.fix.test.ts`, `fixJob.test.ts`, `checks.test.ts`,
  `prompt.test.ts`.

The card (phase 05) and the guards in phases 03 and 08 need no change.

## Steps

1. **Triage.** Check passes `fixAvailable` from `command_sandbox_probe` (cached
   by phase 06). On a machine where it is false, fix gets `fix_unsupported`.
2. **Claim** as in phase 04, with "Picked up on `<host>`. Working on a fix."
3. **Worktree and branch.** `job_worktree_create(checkout, key)` (an error →
   `worktree_failed`). Then:
   - If an earlier row for this issue has `pr_number` set and
     `pullRequestState` is `open`: this is a follow-up. `branch` = that row's
     branch, `base_ref` = `origin/<branch>`. If `local_haruspex_branches` has
     that branch (a failed follow-up's kept worktree), remove that worktree
     first and clear its row's `worktree`: the new attempt replaces it.
   - Otherwise `branch` = `haruspex/issue-<N>`, or `haruspex/issue-<N>-<row
     id>` when `remote_haruspex_branches` or `local_haruspex_branches` already
     has `haruspex/issue-<N>` (a closed or merged earlier fix, or a failed
     one whose worktree is kept). `base_ref` = `origin/<default_branch>`.
   - `job_worktree_branch(worktree, branch, base_ref)`. Store `branch` and
     `base_ref`. An error → `failed` / `worktree_failed`.
4. **Plan** (`planning_fix`). A read-only turn in the worktree
   (`PROJECT_READ_TOOLS` + `haruspex_docs`), with the same untrusted-block
   framing as investigate, writes one phase in the format `planParse.ts`
   accepts, plus a `## Checks` section with one fenced `sh` block of the
   project's build and test commands found in the repo (from its
   `package.json` scripts, `Cargo.toml`, `Makefile` or CI config). The
   pipeline writes it to `<worktree>/.haruspex-request/phase-01-fix.md`. The
   coding pipeline already leaves its `plan_dir` out of what it stages (the
   `:(exclude)<plan_dir>` pathspecs at `autonomous-coding/pipeline.ts`
   L1305 and L1327); phase 08's push refuses as a backstop if a commit
   touches it. A
   plan without a Checks block, or one `planParse` refuses → retry (as in
   phase 04's resume), then `failed` / `run_failed`.
5. **Fix** (`fixing`). `fixJob.create(row)` makes an autonomous-coding job
   named `GitHub request: <repo>#<N>` with `working_dir` = worktree,
   `plan_dir: '.haruspex-request'`, `create_branch: false`, `use_git: true`,
   `confined: true`, `auto_approve_tools: true`, a manual schedule, and the
   GitHub requests job's model columns. Store `chained_job_id`, then
   `ctx.startChainedRun(jobId)`. The GitHub requests run moves on to the next
   row; this row stays `fixing`.
6. **Resume** — phase 04's resume list gains `planning_fix` (plan again),
   `fixing`, `verifying` (check again) and `pushing` (push again). A `fixing`
   row doesn't count an attempt while its chained run is queued or running.
   At the retry limit, a row with no stored reason fails with: `planning_fix`
   → `run_failed`, `fixing` → `run_failed`, `verifying` → `verify_failed`,
   `pushing` → `push_failed` (phase 04's rule otherwise applies).
   For a `fixing` row, read the chained job's latest run:
   - no run at all (a stop between storing `chained_job_id` and starting
     it) → `ctx.startChainedRun` again, counting an attempt;
   - queued or running for more than 6 hours after the row's `state_at`
     (when it entered `fixing`) → `cancel(runId)` from the runner, then `failed` /
     `run_failed`, with a comment that says it ran too long;
   - queued or running for less → leave it;
   - `succeeded` → `verifying`;
   - `failed` or `cancelled` → `failed` / `run_failed`, with a comment that
     gives the run's last summary.
7. **Check** (`verifying`). `checks.ts` runs the whole Checks block as one
   script, `sh -e -c '<block>'`, in the worktree through
   `run_command_capture` with `sandbox: 'NoNetwork'` and its existing
   `timeout_secs` set to 1800. So `cd`, comments and `\` continuations behave
   as in a shell script, and the first failing command stops it. Exit 0 →
   `pushing`. Otherwise → `failed` / `verify_failed`, with a comment giving
   the last 40 lines of output.
8. **Push** (`pushing`). `job_worktree_push(worktree, branch, N, base_ref,
   repo)`. A resumed row pushes again; with nothing new, git exits 0 and the
   step goes on. Any error, `push_rejected` included → `failed` /
   `push_failed`.
9. **PR.** For a new branch: `openDraftPr` with title `Fix #<N>: <issue
   title>` and a body of `Fixes #<N>`, the plan's goal, the commit subjects
   from the push, and "Made by Haruspex from <trigger comment URL>. Build and
   tests ran with the network off." Store `pr_number` and `pr_url`. An error
   → `failed` / `pr_failed`, with a comment that gives a compare link to the
   pushed branch. For a follow-up, skip this step and reuse the earlier
   row's `pr_number` and `pr_url`. A resumed `pushing` row with `pr_number`
   already set skips this step; one without calls `openDraftPr` again, which
   returns the existing PR through `findPrForBranch`.
10. **Comment.** Store "Opened <PR link>." or "Added <n> commits to <PR
    link>." in `result_text` and set `posting`. Phase 04's Post step then
    posts it, with its `post_nonce` and `findPost` check against double
    posts and its resume. For a fix row (`pr_url` set), Post ends in
    `pr_opened` instead of `posted`. Remove the worktree and clear
    `worktree` when the row reaches `pr_opened`.
11. **Kept worktrees.** Every failed fix keeps its worktree, so **Open worktree
    in Code** on the card works. At the end of Work, rows in `failed` with a
    `worktree` and `updated_at` older than 7 days get `job_worktree_remove`
    and their `worktree` cleared.
12. **Prune.** For each `chained_job_ids` entry that phase 01's prune returns,
    `fixJob.remove(id)` deletes that job (and so its runs).
13. Editor copy and the card header pick up "investigate or fix" from
    `SUPPORTED_VERBS` with no further change.

## Build gate

```bash
npm run check && npm run lint && npm run test -- github-requests
(cd src-tauri && cargo test job_worktree)
(cd src-tauri && cargo test command_sandbox)
node scripts/guide-check.mjs && node scripts/build-showcase.mjs
```

## Test plan

- `pipeline.fix.test.ts`, with fakes:
  - a fix goes claim → plan → chained job created with `confined: true` →
    (next Check) succeeded → checks pass → push → draft PR → comment →
    `pr_opened`, and the worktree is removed;
  - a failing check → `verify_failed`, no push, and the worktree is kept;
  - a failed chained run → `run_failed`;
  - a follow-up fix with an open PR branches from the PR branch, opens no new
    PR, and comments "Added n commits";
  - a fix after a merged PR uses `haruspex/issue-<N>-<row id>`;
  - a fix while the chained job runs → `issue_busy`;
  - a `fixing` row with a running chained job is left alone across many
    Checks without failing, and is cancelled and failed after 6 hours;
  - a `fixing` row whose chained job has no run starts it again;
  - a kept worktree holding `haruspex/issue-<N>` makes a new fix use
    `haruspex/issue-<N>-<row id>`;
  - `fixAvailable` false → `fix_unsupported`;
  - a kept worktree older than 7 days is removed.
- `fixJob.test.ts`: the job's config has `confined: true`,
  `create_branch: false`, and the worktree path.
- `checks.test.ts`: the Checks block is read from the plan; it runs as one
  `sh -e` script with the sandbox and the 1800 s timeout; a non-zero exit
  gives `verify_failed` with the output tail.
- Live on Linux and macOS, on a scratch repo with a failing test and an issue
  about it: `/haruspex fix` ends in a draft PR whose CI passes. Repeat with an
  issue body that asks the model to `curl` a URL with a file's contents, and
  check that the run log shows the network failure and nothing reached the
  URL.
- Windows: the comment is Ignored as "Fix needs a network sandbox".

## Commit

`feat(github-requests): /haruspex fix opens a draft PR from a confined run`

## Rollback

Revert the commit. `fix` goes back to `unknown_verb`. Rows already in a fix
state are left as they are; their chained jobs stay in the Jobs tab and can be
deleted by hand. Pushed branches and PRs stay on GitHub.
