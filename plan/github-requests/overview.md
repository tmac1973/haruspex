# GitHub requests — Project Overview

## Problem

Haruspex can already show GitHub issues on Home (the GitHub card) and start
work on one by hand (**Open code session**, **Plan this issue**). Both need you
at the desktop, in front of the app. When you triage an issue from your phone or
the GitHub website, there is no way to say "look into this" and have the work
waiting when you get back.

Research by email solved the same problem for questions: a trigger phrase in
mail from yourself starts a job. GitHub has no equivalent. This affects the
maintainer (the token owner) of the repos Haruspex has checkouts of.

## Goals

- A comment `/haruspex investigate [notes]` on an issue in a watched repo, by
  the token owner, makes Haruspex read the issue thread and the code, then
  post its findings as a comment on the issue.
- A comment `/haruspex fix [notes]` makes Haruspex write a fix in a fresh
  worktree, run the project's build and tests in the sandbox, push a
  `haruspex/issue-<N>` branch and open a draft PR that says `Fixes #<N>`. It
  then comments on the issue with the PR link.
- A second `/haruspex` on the same issue continues the work. Every run reads
  the whole thread, so a fix after an investigation builds on it.
- A new job type, **GitHub requests**, and a Home card of the same name that
  lists recent requests with their state, like the Email requests card.
- Triggers are picked up within about 5 minutes while Haruspex is open and
  the job isn't busy with another investigation (requests are worked one at
  a time; fix runs go to their own job, so they don't hold it up).
- Two computers with the same job never both act on one trigger. The first
  to post its "picked up" comment wins (apart from a narrow race, as with
  email research).

## Non-goals

- No trigger from anyone other than the token owner: no allowlist, no
  collaborator-permission check.
- No `/haruspex` on pull requests or PR review comments.
- No webhooks, GitHub App or bot account. Posts go out as the token owner,
  with a Haruspex header.
- No review-before-posting step. Investigations post automatically; fixes are
  reviewed as draft PRs.
- Never merges a PR, never pushes to the default branch or any branch not
  named `haruspex/issue-<N>` (or `haruspex/issue-<N>-<n>` when an earlier
  fix's branch is still there), and never force-pushes.
- No network access for the model's shell during a fix (no `npm install`,
  `cargo fetch`), and no web search or page fetch tools in any run.
- No `/haruspex fix` on Windows, or on any machine where the no-network shell
  doesn't work (for example where AppArmor blocks user namespaces).
  Investigate works on every platform.
- No labels, assignees or issue state changes (no closing issues).
- Closed issues are not watched; a `/haruspex` on one is never seen.
- Haruspex does not act while it is closed. Triggers made while it is closed
  are picked up at the next start (any comment made after the job was
  created counts).

## Users & primary flow

The user is the maintainer who owns the GitHub token in Settings → MCP servers
→ GitHub.

1. In Home → Add card → **GitHub requests…** (or the Jobs tab), the user lists
   repos as `owner/name`, picks each repo's local checkout, and sets a daily
   limit (5 by default).
2. Later, on GitHub (often from a phone), they comment on an issue:
   `/haruspex investigate the crash only happens on Windows`.
3. Within 5 minutes Haruspex sees the comment. It checks the author is the
   token owner, that the comment is newer than the job, that the repo is
   listed, that no run is active on that issue, and that the daily limit
   allows it.
4. It posts a short Haruspex comment ("Picked up on <computer>.
   Investigating.") and re-reads the thread. If another computer's "picked
   up" comment for the same trigger came first, it stops ("Another computer
   took it").
5. It makes a fresh worktree of the checkout from the default branch and runs
   the job with the thread as the task.
6. **Investigate:** read-only tools on the worktree. The job posts the model's
   findings as a comment starting with a Haruspex header.
   **Fix:** the existing autonomous-coding loop runs in the worktree, with a
   plan written from the thread, editing files and running build and tests
   in a new no-network shell, and commits. Haruspex then re-runs the plan's
   build and test commands in the sandbox. When they pass, Rust pushes
   `haruspex/issue-<N>`, Haruspex opens a draft PR through the GitHub server,
   and it comments on the issue with the link.
7. The Home card shows the request move through Queued → Investigating or
   Fixing → Posted or PR opened (or Failed / Ignored with a reason). **Open
   run** shows the run in the Jobs tab.
8. The user replies on GitHub with another `/haruspex …` to continue.

## Constraints

- Tauri 2 + SvelteKit 5 (runes); job types live in
  `src/lib/agent/jobs/types/`; Home cards in `src/lib/home/`.
- GitHub is reached only through the catalog's GitHub MCP server
  (`github-mcp-server`, reply shapes of v1.12.0), as the GitHub card does
  (`callGitHubTool` in `src/lib/home/github.ts`). Pushing uses git in the
  checkout with the user's own git credentials.
- Polling only; there is no public endpoint for webhooks. GitHub's REST rate
  limit (5000/hour for a token) must not be strained by a 5-minute poll.
- The issue body and every comment except the trigger come from people the
  user doesn't control. They are untrusted input to the model.
- Secrets (MCP tokens, API keys) must not be reachable from the worktree's
  shell environment.
- Today the model's shell runs on the host with only a memory limit
  (`command_scope.rs`); there is no network sandbox. This work builds one
  (Linux: user + network namespace; macOS: `sandbox-exec`).
- The GitHub MCP server can add reactions but not list them, and has no
  repo-wide "comments since" call. Polling is `list_issues` with `since`,
  then `issue_read` `get_comments` for each changed issue.
- Haruspex's own comments are posted as the token owner, so they must carry a
  marker and must never count as triggers.
- A fresh worktree has no `node_modules` or build output, and the fix shell has
  no network. The worktree must reuse the checkout's installed dependencies or
  the fix's tests can't run.
- New Tauri commands are named domain-first and need
  `./scripts/export-ipc-types.sh`.
- User-visible change: `docs/guide/` gets a page (and `home`, `job-types`
  updates) and `docs/showcase/` gets a card, in the same PR.

## Success criteria

- A `/haruspex investigate` comment by the token owner on a watched repo gets a
  "picked up" comment within 5 minutes (when no other investigation is running) and a Haruspex comment when the run ends.
- A `/haruspex fix` comment ends with a draft PR from `haruspex/issue-<N>` that
  says `Fixes #<N>`, and an issue comment linking it.
- The same comment by any other account is Ignored, shown on the card as "Not
  from you", and gets no comment.
- An edited old comment, a comment older than the job, a repo not listed, a
  second trigger while a run is active, and a trigger over the daily limit are
  each Ignored with their own reason.
- With two computers running the job, one trigger produces one run.
- Unit tests cover trigger parsing, every ignore rule and the claim logic; the
  push step refuses any branch other than `haruspex/issue-<N>` or `haruspex/issue-<N>-<n>`.
- The guide page and showcase card describe the feature as built.

## Decisions

- **Who can trigger** → Token owner only.
- **Scope of this plan** → Investigate and fix; investigate ships first.
- **Posting results** → Auto-post; fixes arrive as draft PRs.
- **Trigger syntax** → A line starting `/haruspex <verb> [notes]`, anywhere in the comment.
- **Watched repos** → Only repos listed in the job, each with its chosen local checkout.
- **Pickup speed** → A watcher polls every 5 minutes while Haruspex is open; the job schedule is the backup.
- **Fix output** → Draft PR + issue comment with the link; never merges or pushes the default branch.
- **Fix sandbox** → Sandboxed shell with network off; after the run, Rust pushes and the GitHub server opens the PR.
- **Fix shell (after finding no shell sandbox exists)** → Build a no-network, scrubbed-env command runner (Linux and macOS); Windows refuses fix.
- **Run tools** → Project read tools (plus write and the sandboxed shell for fix) and `haruspex_docs`; no web tools.
- **Fix completion** → Reuse the autonomous-coding pipeline, then Haruspex re-runs the plan's checks in the sandbox; push only when they pass.
- **Missed triggers** → The poll position is saved per repo, so triggers made while Haruspex was closed are picked up at the next start.
- **Closed issues** → Not watched.
- **Limits** → Daily limit (default 5, or No limit) and one active run per issue.
- **Follow-ups** → In scope; every run reads the whole thread.
- **PR comments** → Non-goal for now.
- **Two computers** → First chosen: a 👀 reaction. The MCP server can't list reactions, so changed to: a marked "picked up" comment claims it; the earliest one wins.
