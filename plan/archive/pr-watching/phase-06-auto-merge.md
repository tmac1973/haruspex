# Phase 06 — Auto-merge switch

**Depends on:** 01, 02, 03, 04, 05 (05 only for the "Merged." notification
in the test plan) · **Enables:** nothing later depends on it. It
ships the second switch before Auto-fix, which is the larger change.

## As built

- `allowed_methods` left the `PrApi` trait: the gh backend reads the
  repo's methods itself inside `set_auto_merge`, so nothing else called it.
- GitHub's "Pull request is in clean status" refusal becomes "It can be
  merged now, so there is nothing to wait for: merge it on GitHub."
- The command clears `next_poll_at` and nudges the watcher, and saves the
  snapshot with the new auto-merge (or queue) state, so the switch shows it
  at once.
- The badge shows a **⇣** after the number while auto-merge is on. The
  switch is hidden once the PR is merged or closed.
- `#[allow(dead_code)]` stays on `github_pr` for the failed-job logs only
  (phase 07).
- Not tried against real GitHub, because turning auto-merge on is an
  outward-facing change to a real PR. It's a hand test in #745.

## Goal

An **Auto-merge** switch in the PR badge's menu that turns GitHub's own
auto-merge on or off for the bound PR, with the repo's allowed method. It works
only over `gh`. On the MCP path it is disabled, with a tooltip.

## Files touched

- `src-tauri/src/code_tools/github_pr/commands.rs` — add
  `code_pr_set_auto_merge(session_id, enabled)`.
- `src-tauri/src/lib.rs` — register it.
- `src/lib/components/code/PrBadge.svelte` — the switch.
- `src/lib/ipc/gen/` — regenerated.
- `docs/guide/code-prs.md` — a "Merge it when the checks pass" section.

## Steps

1. `code_pr_set_auto_merge(session_id, enabled)`: read the row; if `via` is
   `mcp`, call `via` once more on the factory's client in case `gh` has since
   been signed in,
   and refuse with `NeedsGh` ("Auto-merge needs gh signed in.") if it is still
   MCP. Fetch a fresh `snapshot`, then call `set_auto_merge` (phase 01) with
   it. Clients come from the `PrApiFactory` with the session's place. On success, patch `auto_merge` and
   call `code_pr_poll_now`, so the snapshot's `auto_merge_enabled` confirms
   it.
2. GitHub refuses auto-merge when the repo doesn't allow it, or when the PR is
   already mergeable with no pending required checks. Pass GitHub's message
   through as the error, trimmed to one sentence. In the second case, the menu
   shows the error and leaves the switch off; the user merges on GitHub.
3. **Switch** in the badge menu, below **Open on GitHub**: label
   **Auto-merge**, `title` "GitHub merges this PR once its required checks
   pass." Its checked state is the snapshot's `auto_merge_enabled`, so a
   change made on github.com shows here at the next poll. On the MCP path it
   is disabled with `title` "Auto-merge needs gh signed in." When the
   snapshot's `merge_queue_base` is set, the label reads **Merge queue**, its
   checked state is `is_merge_queue || auto_merge_enabled`, and the switch
   adds the PR to the queue or takes it out (phase 01's four cases).
4. The badge dot gains a small merge mark while auto-merge is on.
5. Merging itself needs nothing new: phase 03 sees `Merged`, and phase 05
   notifies.

## Build gate

The Rust gate (fmt, clippy, test); `npm run check`, `npm run lint`, `npm run
format:check`, `npm run test`; the export script leaves no diff; `node
scripts/guide-check.mjs`.

## Test plan

- Command tests with a fake client: the MCP path refuses with `NeedsGh`; the
  gh path calls `set_auto_merge` with `Squash` when every method is allowed,
  and with `Rebase` when only rebase is; a `merge_queue_base` PR passes no
  method; `enabled: false` on a queued PR dequeues it, and on any other PR
  disables auto-merge.
- By hand, merge queue: on a scratch public repo in an organization, with a
  ruleset that requires a merge queue on `main`, the switch reads **Merge
  queue**, queues the PR, and takes it out again.
- A component test: the switch is disabled with the MCP tooltip, and reflects
  `auto_merge_enabled`.
- By hand, on a scratch PR in this repo: turn it on, see "Auto-merge enabled"
  on github.com, let checks pass, see the merge and the "Merged."
  notification. Turn it off on github.com and see the switch follow.

## Commit

`feat(code): turn on GitHub auto-merge from a session's PR badge`

## Rollback

Revert the commit. A PR that already has GitHub auto-merge on keeps it, since
GitHub owns that state; the user turns it off on github.com.
