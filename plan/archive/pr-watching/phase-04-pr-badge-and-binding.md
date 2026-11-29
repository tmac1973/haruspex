# Phase 04 — PR badge, automatic binding and Link PR…

**Depends on:** 01, 02, 03 · **Enables:** 05 (the guide page it adds), 06 and 07
(the switches go in this badge's menu).

## As built

- The window-focus poll lives in `PrBadge.svelte`, not the store. Only the
  visible session's header asks, which is the one the user is looking at.
- `SessionPr` is created in the `CodeSession` constructor and disposed with
  it. `afterTurn` runs after the end-of-turn `refreshGit`, with a `pushed`
  flag set in `onToolEnd` by `touchesPr` (`git push`, `gh pr`).
- The MCP server id comes from `githubServer()`, and is passed only while
  that server is enabled.
- `src/lib/e2e/codeDb.ts` mocks `code_pr_*`. The e2e fixture fails any
  command without a mock, so every Code spec needs them. Link PR… binds any
  `e2e/project` PR, with one failing check.
- `src/lib/guide/site.test.ts` counts guide pages; it went from 68 to 69.
- The guide page says notifications don't exist yet. Phase 05 removes that
  line.

## Goal

The first change users can see. After a turn ends, a session binds the open PR
for its branch with no click. A badge in the session header shows the PR's
number and check state, and **Link PR…** binds one by URL. This phase adds the
guide page and the showcase card that later phases extend.

## Files touched

- `src/lib/code/pr.svelte.ts` — new. Per-session PR state, the
  `code-pr-changed` listener, and `bindAfterTurn`.
- `src/lib/stores/code.svelte.ts` — a `pr` field on `CodeSession`; call
  `bindAfterTurn` after `refreshGit` at the end of a turn (about l.1203); load
  the row on open; poll now on window focus.
- `src/lib/code/sessionView.ts` — a `pr` field and a `prs` capability (true for
  local sessions).
- `src/lib/peers/remoteCodeSession.svelte.ts` — `prs: false` in the `REMOTE`
  capabilities, `pr: null`.
- `src/lib/components/code/PrBadge.svelte` — new. The badge and its menu.
- `src/lib/components/code/CodeSessionHeader.svelte` — render `PrBadge` right
  after `CodeBranchControl`, inside the `session.capabilities.git` block, when
  `capabilities.prs` is set.
- `docs/guide/code-prs.md` — new guide page.
- `src/lib/guide/guide.ts` — add `'code-prs'` after `'code-sessions'` in the
  page order.
- `src/lib/guide/pages.test.ts` — add the page to the expected list.
- `docs/guide/code-sessions.md` — replace "there is no merge button" with a
  pointer to the `code-prs` page, keeping the page under 6 KB.
- `docs/showcase/code.md` — a new card, "Keep an eye on the PR a session
  opened".

## Steps

1. **State.** `src/lib/code/pr.svelte.ts` exports `class SessionPr` with
   `$state` fields `row: CodeSessionPr | null` and `error: string | null`, and
   `load(sessionId)` that calls `invoke('code_pr_get', …)`. A single module
   listener on `code-pr-changed` updates the open session with that id. It is
   started once per window by the store, like the task handlers.
2. **Automatic binding.** `bindAfterTurn(session)`: if `session.git?.branch`
   is set, and differs from `git.default_branch`, and the session has no row
   whose PR is open, call `invoke('code_pr_find', { sessionId, branch })`. If
   the last turn ran a `run_command` whose command contains `git push` or
   `gh pr`, also call `code_pr_poll_now` afterwards. Detect this in the
   existing `onToolEnd` hook in `CodeSession.turn()` (about l.1163), which
   sets a `pushedThisTurn` flag. Errors go to `logDebug`, not to the user:
   automatic binding is best-effort.
3. **Branch switch.** When `refreshGit` finds that the branch has changed and
   the bound row's `head_branch` is not the new branch, keep the row. A PR
   stays bound until it closes or the user picks **Unlink**. Two guards keep
   it: `bindAfterTurn` skips the call (step 2), and `code_pr_find` returns a
   bound open row unchanged (phase 02).
4. **Focus.** On the window's focus event, call `code_pr_poll_now` for each
   open session with a bound row.
5. **Badge** (`PrBadge.svelte`), styled like the `.runs-on` badge:
   - Text: `#123` and a state dot: grey pending, green passed, red failed,
     amber conflict, purple merged, grey struck-through closed.
   - `title` tooltip: the PR title, "Checked via gh" or "Checked via the GitHub
     MCP server", the time of the last check, and the error text when the last
     poll failed.
   - Click opens a small menu: **Open on GitHub** (opens the URL with the
     opener plugin), the list of failing checks with links, and **Unlink**.
     Phases 06 and 07 add their switches to this menu.
   - With no row, a muted **Link PR…** button shows in the same place. It
     opens a one-line field; Enter calls `code_pr_link`, and an error shows
     under the field in one sentence.
6. **Guide page** `docs/guide/code-prs.md`, with `title` and `description`
   frontmatter. Headings: "See the PR a session opened", "Link a PR by hand",
   "What the badge shows", "What it doesn't do". It names github.com only, `gh`
   first with the GitHub MCP server as the fallback (see the `integrations`
   page), that watching stops when the app quits, and that a session on
   another computer is watched by that computer.
7. **Showcase card** in `docs/showcase/code.md`, in the card format at the top
   of `scripts/build-showcase.mjs`. Tab: Code. Required settings: `gh` signed
   in, or Settings → Integrations → GitHub. Read more: `code-prs`.

## Build gate

`npm run check`, `npm run lint`, `npm run format:check`, `npm run test`,
`node scripts/build-showcase.mjs`, `node scripts/guide-check.mjs`; the Rust
gate from phase 03 still passes.

## Test plan

- Unit tests in `src/lib/code/pr.test.ts`: `bindAfterTurn` skips the default
  branch, skips a session whose row's PR is open, calls `code_pr_find` when
  the row's PR merged or closed, and calls `code_pr_find`
  otherwise (mocked `invoke`); a session with a bound open PR on another
  branch makes no call; a `code-pr-changed` event updates only the
  matching session.
- A component test for `PrBadge.svelte` renders each state's dot and the
  tooltip text.
- e2e UI preview (vite on 1430, as in the worktree preview notes) shows the
  badge for a mocked row in each state, and **Link PR…** with an error.
- By hand in a dev build: ask a session to open a PR on a scratch branch; the
  badge appears after the turn and turns red, then green, as CI runs. Link a
  PR from another repo and see the one-line refusal. A WSL session on wintest
  binds through the distro's `gh`.

## Commit

`feat(code): show and bind the pull request a Code session opened`

## Rollback

Revert the commit. Rows bound while it was live stay in the table, and the
phase 03 watcher keeps polling them with no one listening. That costs a few
requests a minute and is harmless. To stop it, also revert phase 03, or delete
the rows.
