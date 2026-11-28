# Phase 02 — GitHub reads and writes

**Depends on:** 01 (uses `isHaruspexComment`, `parsePost`, `MARKER`,
`postMarker`) · **Enables:** 04 (polling, claiming, posting), 09 (draft PR and
PR state)

## Goal

A model-free TS module that talks to GitHub through the catalog's GitHub MCP
server, as the GitHub card does: who the token owner is, which open issues
changed since a time, their comments, posting a comment, opening a draft PR and
reading a PR's state. Reply shapes are captured from the pinned server
(v1.12.0) as fixtures, so the parsing is tested, not guessed.

## Files touched

- `src/lib/github/requests.ts` (new) — the calls below.
- `src/lib/github/requests.fixtures.ts` (new) — real replies from v1.12.0,
  trimmed and anonymised.
- `src/lib/github/requests.test.ts` (new).
- `src/lib/home/github.ts` — its `get_me` call (L383) is replaced by
  `ownerLogin()` from `requests.ts`.

## Steps

1. Capture fixtures first. With the GitHub MCP server running against a scratch
   repo, call `get_me`, `list_issues` (`state: OPEN`, `since`, `orderBy:
   UPDATED_AT`, `direction: DESC`), `issue_read` `get` and `get_comments`,
   `add_issue_comment`, `create_pull_request` (`draft: true`),
   `list_pull_requests` (`head`) and `pull_request_read` `get`, and save the
   replies.
2. `ownerLogin()` — `get_me`'s `login`, cached for the life of the window and
   cleared when the GitHub server's status leaves Ready.
3. Comment ids: read `id` from each comment. If a fixture shows `id` missing,
   parse it from `html_url`'s `#issuecomment-<id>` instead; the parser does
   both, `id` first, and a test covers each.
4. `changedIssues(repo, since)` — `list_issues` with `state: OPEN`, paging with
   the `after` cursor and `perPage` 50 until an issue's `updated_at` is older
   than `since`. Returns `{ number, title, updatedAt, isPullRequest }`. Closed
   issues are not watched (a non-goal).
5. `issueThread(repo, number)` — `issue_read` `get` plus every page of
   `get_comments` (`perPage` 100). Returns the issue (title, body, author,
   labels, url) and comments `{ id, author, body, createdAt, updatedAt, url,
   isHaruspex }`, oldest first.
6. `postComment(repo, number, body, nonce)` — the caller makes and stores the
   nonce first, so a retry can tell whether the post landed. It prefixes `MARKER`,
   `postMarker(nonce)` and a first line `**Haruspex**`, and calls
   `add_issue_comment`. It returns the new comment's id and URL from the
   reply. When the reply lacks them, it reads `get_comments` once and takes
   the comment whose `parsePost` nonce matches. Claim comments pass their own
   `claimMarker` in `body` and get the same prefix.
   `findPost(repo, number, nonce)` — the comment whose `parsePost` nonce
   matches, or null.
7. `openDraftPr(repo, { head, base, title, body })` —
   `create_pull_request` with `draft: true` and `maintainer_can_modify:
   false`. Returns `{ number, url }`. When GitHub says a PR for that head
   already exists, it returns `findPrForBranch` instead.
8. `findPrForBranch(repo, branch)` — `list_pull_requests` with `head:
   <owner>:<branch>`, `state: open`; the first one's `{ number, url }`, or
   null.
9. `pullRequestState(repo, number)` — `pull_request_read` `get`; returns
   `open`, `closed` or `merged`.
10. Every function calls `callGitHubTool` and throws on a tool error; callers
    map errors to request reasons.

## Build gate

```bash
npm run check && npm run lint && npm run test -- src/lib/github src/lib/home/github
```

## Test plan

- Parsing tests on every fixture: paging stops at `since`; PRs are marked;
  comments come back oldest first with `isHaruspex` set; ids from `id` and
  from `html_url`.
- `postComment` adds the markers and header exactly once, and finds its
  comment by nonce when the reply has no id; `findPost` finds it later.
- `openDraftPr` falls back to `findPrForBranch` on the "already exists" error.
- A tool error reply throws with the server's text.
- The GitHub card's tests still pass with `ownerLogin()`.
- By hand: run each call against a scratch repo from a dev build's console.

## Commit

`feat(github): issue thread, comment and draft PR calls for GitHub requests`

## Rollback

Revert the commit. Nothing outside the new module calls it yet, apart from the
GitHub card's owner lookup, which goes back to its own `get_me` call.
