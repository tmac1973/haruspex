# Phase 05 — GitHub requests Home card

**Depends on:** 01 (rows), 04 (the job type the card owns, `RepoRows`,
`SUPPORTED_VERBS`) · **Enables:** 09 (fix states, PR links and kept worktrees
show on this card)

## Goal

A **GitHub requests** Home card, like Email requests: it makes its own job
from an add form, lists the last 20 requests with their state and reason, and
reaches the Remote control page through the engine. It already handles every
state and reason in phase 01, so phase 09 needs no card change.

## Files touched

- `src/lib/home/githubRequests.ts` (new) — `HomeGitHubRequest`,
  `STATE_LABELS`, `REASON_LABELS`, `stateLabel`, `reasonLabel`, `triggerHint`.
- `src/lib/home/cardTypes.ts` — a `github_requests` entry (kind `judged`,
  `jobType: 'github_requests'`, `itemLabel: 'request'`, `notifies: true`,
  `unavailable` from `serverNotice()`).
- `src/lib/components/home/cards/GitHubRequestsCard.svelte` (new).
- `src/lib/components/home/forms/GitHubRequestsForm.svelte` (new) — `RepoRows`
  and the daily limit.
- `src/lib/engine/home.ts`, `src/lib/engine/types.ts` — `githubRequestsPayload`
  (20 rows) next to `emailRequestsPayload` (L171–198, L581–587).
- `src/web/components/home/GitHubRequestsCard.svelte` (new) — the Remote
  control page's view.
- `docs/guide/home.md` — a "Let Haruspex act on issue comments" section
  pointing at the `github-requests` page.
- `docs/showcase/code.md` — the phase 04 card names **Add card → GitHub
  requests…**.
- Tests: `githubRequests.test.ts`, the `engine/home` payload test, a card
  test.

## Steps

1. `HomeGitHubRequest`: `{ id, repo, issue, verb, state, reason, at,
   commentUrl, resultUrl, prUrl, worktree, runId, chainedJobId }`.
2. State labels: Queued, Picking up, Investigating, Planning fix, Fixing,
   Checking, Pushing, Posting, Posted, PR opened, Failed, Ignored. Reason
   labels: "Not from you", "Before the job", "Repo not listed", "Edited",
   "Pull request", "Unknown command", "Fix needs a network sandbox", "Already
   working on it", "Daily limit", "Another computer took it", "Couldn't make a
   worktree", "Run failed", "Checks didn't pass", "Couldn't push", "Couldn't
   open PR", "Couldn't post".
3. `triggerHint(repos)` → "Comment `/haruspex <verb>` on an issue in
   <repos>.", with the verbs from `SUPPORTED_VERBS` joined by " or ". The card
   header shows it.
4. Rows, newest first: `repo#N`, verb, state, reason (for Ignored and Failed
   only), and time. Clicking a row opens `prUrl`, else `resultUrl`, else
   `commentUrl`, in the browser. **⋯** has **Open trigger comment**; **Open
   run** (the GitHub requests run, `runId`, in the Jobs tab); **Open fix run**
   when `chainedJobId` is set (that job's latest run); and **Open worktree in
   Code** when the state is Failed and `worktree` is set
   (`openCodeSessionAt(worktree)`).
5. Greyed out with the `serverNotice()` text while the GitHub server isn't
   Ready.
6. **Notify on new items** names each new Posted or PR opened row.
7. The engine payload maps rows to `HomeGitHubRequest` exactly as the card
   does, so the Remote control page shows the same list (without the Code
   and Jobs menu items, which need the desktop).

## Build gate

```bash
npm run check && npm run lint && npm run test -- githubRequests engine/home
npm run build:web
node scripts/guide-check.mjs && node scripts/build-showcase.mjs
```

## Test plan

- Label and reason tests: every phase 01 state and reason has a label; an
  unknown one shows as itself.
- Card test with fixture rows: order; the reason shows only for Ignored and
  Failed; **Open fix run** and **Open worktree in Code** appear only when
  their fields are set; greyed out without the server.
- Engine payload test: 20 rows, the same labels.
- By hand: add the card, run a request from phase 04, and watch it move
  through its states; open the Remote control page and see the same rows.

## Commit

`feat(home): GitHub requests card`

## Rollback

Revert the commit. Cards of this type then render as unknown cards and can be
removed; their jobs stay in the Jobs tab.
