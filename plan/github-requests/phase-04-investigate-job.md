# Phase 04 — GitHub requests job: investigate

**Depends on:** 01 (store, cursors, triage, markers), 02 (GitHub calls), 03
(worktrees, `workingDir` override) · **Enables:** 05 (the Home card shows its
rows), 09 (fix adds a second verb to this pipeline)

## Goal

A new job type, **GitHub requests**, that polls the listed repos every 5
minutes, claims `/haruspex investigate` comments by the token owner with a
marked "picked up" comment, runs a read-only model turn in a fresh worktree
with the thread as context, and posts the findings on the issue. It ships with
its guide page and showcase card. `/haruspex fix` is ignored as
`unknown_verb` until phase 09.

## Files touched

- `src/lib/agent/jobs/types/github-requests/config.ts` (new) — config shape.
- `src/lib/agent/jobs/types/github-requests/definition.ts` (new) — the
  `JobTypeDefinition`, copied in shape from `email-research/definition.ts`,
  and `export const SUPPORTED_VERBS = ['investigate']`.
- `src/lib/agent/jobs/types/github-requests/RepoRows.svelte` (new) — the
  repo + checkout rows, used by the editor here and the Home form in phase 05.
- `src/lib/agent/jobs/types/github-requests/Editor.svelte` (new).
- `src/lib/agent/jobs/types/github-requests/pipeline.ts` (new) — Check and
  Work steps.
- `src/lib/agent/jobs/types/github-requests/prompt.ts` (new) — the
  investigate prompt and tool list.
- `src/lib/agent/jobs/types/github-requests/watch.svelte.ts` (new) — the
  5-minute poll.
- `src/lib/agent/jobs/types/index.ts` — `registerJobType` after email
  research.
- `src/lib/stores/jobs.svelte.ts` — add `'github_requests'` to `JobType`
  (L16–28).
- `src/lib/agent/jobs/runner.svelte.ts` — add `'github'` to `RunTrigger`
  (L740).
- `src/lib/home/workOnIssue.ts` — export `checkoutOf`.
- `src/routes/+layout.svelte` — start and sync the watch next to the email
  watch (L428–434, L489), main window only.
- `src-tauri/src/util/host.rs` (new), `src-tauri/src/util/mod.rs` — move
  `host_name()` out of `remote/server.rs:415`; new command
  `system_host_name`. `remote/server.rs` imports it.
- `src-tauri/src/lib.rs` — register `system_host_name`.
- `docs/guide/github-requests.md` (new), `docs/guide/job-types.md`,
  `docs/guide/jobs.md` — the job type.
- `docs/showcase/code.md` — a card: "Ask Haruspex to look into an issue from
  your phone".
- Tests: `config.test.ts`, `pipeline.test.ts`, `prompt.test.ts`,
  `watch.test.ts`, `Editor.test.ts`.

## Steps

1. Config (`type_config`): `repos: { repo: string; checkout: string }[]` and
   `daily_limit: number | null` (default 5; null is **No limit**). The job's
   `working_dir` stays empty. `validate` refuses a working dir, an empty repo
   list, a repo not shaped `owner/name` (`badRepo` from `home/github.ts`), and
   a checkout whose `origin` isn't that repo (`code_checkout_find(repo,
   [checkout])` returns null).
2. Editor: `RepoRows` (the `owner/name` field and a folder picker for the
   checkout, prefilled with `checkoutOf(repo)`), and the daily limit with
   **No limit**. One line of copy: "Comment `/haruspex <verb>` on an issue to
   start.", with the verbs from `SUPPORTED_VERBS` joined by " or ".
   `available` is false, with `serverNotice()` as the reason, while the GitHub
   server isn't Ready.
3. Default schedule: hourly (the backup check). `supportsSchedule: true`.
4. Watch: for each enabled `github_requests` job, `setInterval` 5 minutes →
   `enqueue(jobId, 'github')`, re-synced from an `$effect` on the jobs list as
   `syncEmailWatch` is. A tick is skipped while the GitHub server isn't Ready.
5. Pipeline step **Check**:
   1. **Resume.** For each row of this job in `claiming`, `investigating` or
      `posting`: increase `attempts`. If `attempts` is now over 2, set
      `failed` with the reason already stored on the row by its last failed
      attempt (each failed attempt writes its reason to `reason` while the row
      keeps its state), or, when none is stored, the reason for its state
      (`claiming` → `post_failed`, `investigating` → `run_failed`, `posting`
      → `post_failed`). Otherwise
      work it again from its state (step 6), routed by its `verb`.
   2. **Poll.** For each listed repo, `since` = its cursor's `polled_at` minus
      10 minutes, or `job.created_at` when there is no cursor. Record `now`
      before reading. `changedIssues(repo, since)`; for each issue,
      `issueThread`; for each comment that isn't `isHaruspex`, has a trigger,
      and isn't already in the store (`by_comment`): run `decide` with
      `supportedVerbs: SUPPORTED_VERBS`, `fixAvailable: false`, `issueBusy`
      from `active_for_issue`, and `claimedToday` read fresh with
      `count_since(job.id, localMidnight(now))` after each insert. Ignored ones
      are inserted as `ignored` with their reason. Acted-on ones are inserted
      as `queued`.
      When the repo's poll finishes without an error, set its cursor to the
      recorded `now`.
   3. The owner login comes from `ownerLogin()`.
6. Pipeline step **Work**, for each `queued` row (and each resumed row) in
   comment order, one at a time:
   1. **Claim** (`claiming`). Set `run_id` to `ctx.runId`. A resumed
      `investigating` row skips the claim and starts at step 2 with a new
      worktree. If the row has no
      `claim_nonce`, make one and store it, then post "Picked up on
      `<system_host_name>`. Investigating." with `claimMarker`, and store
      `claim_comment_id`. Re-read the thread. The winning claim is the oldest
      comment by the owner whose `parseClaim` names this trigger's comment
      id (tie: lower comment id). No claim with our nonce in the thread (a
      resumed row whose post never landed) → clear `claim_nonce` and leave
      the row in `claiming` for the next Check. The winner's nonce isn't ours
      → `ignored` / `claimed_elsewhere`; stop for this row. Ours → set
      `claimed_at`.
   2. **Worktree.** `job_worktree_create(checkout, key)`; store `worktree`. An
      error → `failed` / `worktree_failed`. A non-null `warning` goes to the
      run log, and work continues.
   3. **Investigate** (`investigating`). `ctx.runJobTurn` with `workingDir:
      worktree`, `toolAllowlist: [...PROJECT_READ_TOOLS, 'haruspex_docs']`,
      `turnKind: 'github_requests.investigate'`. The prompt (`prompt.ts`) gives
      the trigger's notes as the user's instruction, and the issue and every
      other comment inside a fenced, labelled block that says it is
      untrusted text from other people. It asks for what the issue reports,
      where in the code it happens (paths and lines), the likely cause, and a
      suggested fix, in Markdown under 60 000 characters. Store the answer in
      `result_text`.
   4. **Post** (`posting`). If the row has no `post_nonce`, make one and store
      it. A resumed row first calls `findPost` with it; a hit means the post
      landed, so it skips to `posted`. Otherwise `postComment(result_text +
      footer, post_nonce)`, where the footer names the model. Set `posted` and
      `result_comment_url`. An error leaves the row in `posting`; the next
      Check retries it (resume, step 5.1).
   5. A model error leaves the row in `investigating` for a retry. When the
      retry limit is hit (step 5.1), post "Couldn't finish: <the error
      message's first line, cut to 200 characters>" before setting `failed`.
   6. **Clean up (investigate).** `job_worktree_remove(worktree)` as soon as
      the turn ends, whatever its outcome, and clear `worktree`.
7. After Work: `pruneGitHubRequests(job.id)`, then `job_worktree_remove` for
   each returned worktree that still exists. Then `ctx.setResult({ items,
   posted, failed, ignored })` with a `resultSchema` like email research's,
   then `finalizeRun`.
8. Guide page `github-requests.md` (under 6 KB): set it up, start a request,
   what it checks (from you, after the job was made, an open issue in a listed
   repo, not edited, one at a time per issue, the daily limit), the "picked
   up" comment and why two computers may each leave one, what it reads, and
   what it can't do (no web, no fix yet, no closed issues or pull requests,
   Haruspex must be open, and it posts as you).

## Build gate

```bash
npm run check && npm run lint && npm run test -- github-requests
(cd src-tauri && cargo fmt -- --check && cargo clippy && cargo test host)
./scripts/export-ipc-types.sh && git diff --exit-code src/lib/ipc/gen
node scripts/guide-check.mjs && node scripts/build-showcase.mjs
```

## Test plan

- `pipeline.test.ts`, with faked GitHub calls and a fake `runJobTurn`:
  - an owner's trigger is claimed, investigated in the worktree path, posted,
    and the worktree removed;
  - a stranger's trigger is stored `ignored` / `not_owner`, and nothing is
    posted;
  - a Haruspex comment that quotes `/haruspex investigate` is skipped;
  - a second computer's earlier claim → `claimed_elsewhere`, and no result
    post;
  - a resumed `posting` row posts without a new model turn, and a resumed
    row whose post already landed doesn't post again;
  - three triggers in one poll with one left under the limit: one `queued`,
    two `daily_limit`;
  - a resumed `investigating` row gets a new worktree;
  - a resumed `claiming` row whose claim never landed claims again;
  - a third failed post → `failed` / `post_failed`;
  - a worktree error → `worktree_failed`;
  - the cursor moves only after a clean poll, and a trigger older than the
    last start but newer than the job is picked up;
  - `fix` → `unknown_verb`.
- `prompt.test.ts`: the thread sits inside the untrusted block, and the notes
  sit outside it.
- Live, on a scratch repo with a dev build: a comment from the owner account
  gets the claim within 5 minutes and the findings after the run. A comment
  from a second account gets nothing on GitHub.

## Commit

`feat(github-requests): a job that investigates /haruspex comments on issues`

## Rollback

Revert the commit. The job type disappears from the picker; existing
`github_requests` jobs show as an unknown type, as any removed type does. Rows
stay in the table.
