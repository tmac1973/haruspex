# PR watching for Code sessions — Project Overview

Tracks GitHub issue #1391.

## Problem

A Code session can open a pull request through `gh` in its shell, but after
that Haruspex forgets it. Nothing watches the PR's CI, so a failed check, a
merge conflict or a review comment waits until the user goes to github.com and
looks. The fix then means coming back to the session, pasting the failure in,
and asking for a fix by hand.

What exists today doesn't cover this. The GitHub MCP server's default tools only
read. The Home GitHub card shows PRs from *other* people every 15 minutes and
does nothing with them. A scheduled job could poll `gh pr checks`, but it isn't
tied to the session that wrote the code, and Jobs never drive a Code session.

## Goals

- A Code session knows which open PR belongs to it, and shows it (number, state,
  checks) in the session header.
- While the app runs (window open or hidden to the tray), Haruspex watches each
  bound PR's checks, mergeability and comments, and stops when the PR merges or
  closes.
- **Auto-fix** (off by default, per PR): a failed check, a merge conflict or a
  new comment (bots included) starts a turn in the owning session, which fixes,
  commits and pushes to the PR branch.
- **Auto-merge** (off by default, per PR): turns on GitHub's own auto-merge, so
  GitHub merges once the required checks pass.
- Desktop notifications when a PR merges or closes, when all checks pass, when
  something needs the user and Auto-fix is off, and when Auto-fix gives up.
- Works for any Code tab user on github.com, for sessions on the host, in a WSL
  distro, or in a Windows folder.

## Non-goals

- GitHub Enterprise Server, GitLab, Gitea or any other forge.
- Webhooks, a relay, or any server of Haruspex's own. Polling only.
- Watching while the app is quit or the computer sleeps. On the next start, a
  catch-up check covers what was missed.
- Watching from this computer a session that runs on another computer. That
  computer's Haruspex does the watching. Remote session views get no PR badge
  in v1.
- A merge loop of Haruspex's own. Auto-merge is GitHub's feature.
- Archiving the session when its PR closes. That is a later change.
- A special unattended approval mode. Auto-fix turns use the session's normal
  approval rules.
- Opening PRs for the user. The agent still runs `gh pr create` itself.

## Users & primary flow

Any Code tab user who works on a github.com repo they can push to.

1. The user asks the session to make a change and open a PR. The agent runs
   `gh pr create` as it does today.
2. When the turn ends, Haruspex looks up an open PR for the session's current
   branch on `origin`, finds it, and binds it. The header shows a PR badge with
   its number and check status. (A PR opened elsewhere binds the same way, or by
   pasting its URL into **Link PR…**.)
3. The user turns on **Auto-fix**, **Auto-merge**, or both from the badge.
4. Haruspex checks the PR every minute while checks run, and every 5 minutes
   once it has been quiet for 30 minutes.
5. A check fails. If the session is busy, the event is held until the turn
   ends. If the session's sub-tab is closed, Haruspex loads it in the
   background without switching the visible tab. Then it starts a turn with the
   failing check's name and a log excerpt.
6. The agent fixes, commits and pushes. CI runs again. If a command needs
   approval, the turn waits for the user and a notification says so.
7. If the same problem comes back after as many Auto-fix turns as the try
   limit (Settings → Code, default 3), Auto-fix turns off for that PR and a
   notification says it gave up.
8. Checks go green. A notification says so. With Auto-merge on, GitHub merges,
   and a notification says the PR merged. Watching stops.

## Constraints

- Stack: Tauri 2 (Rust) and SvelteKit 5 with runes. Code sessions live in
  `src/lib/stores/code.svelte.ts` and `src-tauri/src/db/code_sessions.rs`.
- GitHub access goes through `gh` first, run where the session's git runs (the
  host, inside the WSL distro, or PowerShell). If `gh` is missing or signed out,
  it falls back to the GitHub MCP server (`src/lib/home/github.ts`). That path
  only reads, so its read-only token is enough for watching and Auto-fix (the
  agent pushes with git). Auto-merge needs `gh`. Haruspex never posts comments.
- A turn needs the session loaded in some window. Background loading must not
  steal the visible sub-tab (today `openSession` and `adopt` set `activeId`).
- The poller is a Rust background loop, so a webview reload doesn't reset it.
  It keeps running when the window is hidden to the tray and stops when the app
  quits. The webviews only listen for its events and start turns.
- Auto-fix is offered only on a PR that the signed-in account can push to.
- Auto-merge picks the repo's allowed method: squash, else merge, else rebase.
  Merge-queue branches use the queue.
- UI copy follows the project rule: one short sentence, details in a tooltip,
  full Settings paths.
- `docs/guide/code.md` and `docs/guide/code-sessions.md` are at the 6 KB page
  cap, so the feature gets its own guide page, and a showcase card.
- Changing a Tauri command or a `#[ts(export)]` struct means running
  `./scripts/export-ipc-types.sh`.

## Success criteria

- A PR opened by the agent with `gh pr create` binds to its session after the
  turn ends, with no click.
- **Link PR…** binds a PR by URL. A PR on another repo, or a closed PR, is
  refused with a one-line reason.
- The badge shows the right check state within one poll interval of GitHub
  changing it.
- With Auto-fix on, a failing check starts exactly one turn. A second event
  that arrives during that turn is held and delivered after it ends as one
  message.
- With Auto-fix on, a session whose sub-tab was closed gets its turn without
  the visible sub-tab changing.
- After the try limit is reached, Auto-fix turns itself off and notifies.
- Auto-merge turns on GitHub auto-merge with the right method. Turning it off
  turns GitHub auto-merge off.
- With `gh` signed out and the GitHub MCP server running, watching still works.
  The badge says which one it uses in a tooltip.
- After the app restarts, every bound open PR is checked once, and events that
  happened while it was quit are handled.
- WSL sessions use the distro's `gh`.
- Unit tests cover the poll scheduler, event diffing, the try counter and the
  merge-method choice. A live test drives one real PR through fail → Auto-fix
  → green → merged.
- The new guide page and showcase card describe it, and the Guide check
  passes.

## Decisions

- **Audience** → any Code tab user; the general path comes first.
- **Hosts** → github.com only.
- **When it watches** → while the app process runs, tray included; a catch-up
  check on start. No webhooks.
- **What Auto-fix may do** → fix, commit and push to the PR branch with the
  session's normal tools.
- **Events that wake the session** → failed checks, merge conflicts, review and
  conversation comments, bot comments included.
- **Fix limit** → a setting in Settings → Code, default 3 tries per problem;
  then Auto-fix turns off for that PR and notifies.
- **Event during a turn** → held, and delivered as one message when the turn
  ends, after a re-check.
- **Merge method** → the repo's allowed method (squash, merge, rebase in that
  order); merge queues use the queue.
- **Notifications** → merged or closed; Auto-fix gave up; needs you (Auto-fix
  off); all checks passed.
- **Archive on close** → left out of v1.
- **Switch defaults** → Auto-fix and Auto-merge both start off.
- **GitHub access** → both: `gh` first, the GitHub MCP server as fallback.
- **Session kinds** → host, WSL and Windows-folder sessions. Sessions on other
  computers are watched by that computer.
- **Approvals in Auto-fix turns** → the session's normal rules; a turn that
  needs approval waits and notifies.
- **Event for a closed sub-tab** → load the session in the background without
  switching tabs, run the turn, keep the sub-tab open.
- **Binding** → branch lookup on `origin` after each turn, plus **Link PR…** by
  URL.
- **Polling** → 60 s while checks run or after a push; 5 min after 30 quiet
  minutes; at once when the window regains focus.

Implementation decisions (Stage 2):

- **Where the poller runs** → a Rust background loop that stores state and
  emits Tauri events; the webviews render and start turns.
- **Storage** → a new `code_session_prs` table, one row per session.
- **Delivering Auto-fix events** → held in the PR row's `pending` column and
  taken by the session's idle flush. The task notice registry is not reused.
- **Auto-merge on the MCP path** → not offered; the switch needs `gh`.
- **Phases and pull requests** → one PR per phase.
