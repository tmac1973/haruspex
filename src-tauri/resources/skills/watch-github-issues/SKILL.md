---
name: watch-github-issues
description: Draft a GitHub requests job, which watches repositories for /haruspex investigate and /haruspex fix comments on their issues and acts on them. Use when the user wants Haruspex to watch a repository, act on issue comments, or set up a GitHub requests job.
---

# Draft a GitHub requests job

A GitHub requests job watches repositories on GitHub. When the user comments `/haruspex investigate` on an issue, Haruspex posts its findings there. When the user comments `/haruspex fix`, it makes the change in a worktree, runs the tests with the network off, and opens a draft pull request. Only the user's own comments count. For the details, read the `github-requests` page with `haruspex_docs`.

You draft the job with `propose_job`. It opens in the Jobs tab unsaved, and nothing runs until the user saves it.

## 1. Find each repository and its checkout

The job needs, for each repository, its `owner/name` on GitHub and the absolute path of a local clone whose `origin` is that repository.

- In the Code tab, the session's folder is usually the checkout. Run `git remote get-url origin` and `git rev-parse --show-toplevel` there, and read `owner/name` from the remote URL (`git@github.com:owner/name.git` or `https://github.com/owner/name`).
- If the user names other repositories, ask where their clones are. Don't guess a path.
- If a folder has no GitHub `origin`, say so. The job can't watch it.

Ask with `ask_user_question` whether to watch only these repositories or more. One question at a time.

## 2. Settle the daily limit

The job acts on at most 5 requests a day by default. Ask once whether that suits, with options such as 5, 10 and No limit. For No limit, leave `dailyLimit` out and tell the user to pick **No limit** in the editor.

## 3. Draft it

Call `propose_job` with:

- `job_type`: `github_requests`
- `name`: `GitHub requests: <name>`, or a short name for several repositories
- `settings.repos`: `[{"repo": "owner/name", "checkout": "/absolute/path"}]`, one entry per repository
- `settings.dailyLimit`: the number, when it isn't 5
- `brief`: one sentence on what the job is for

Leave `working_dir` out: this job has none. If the tool returns an error, fix what it names and call it again.

## 4. Tell the user what's left

Say in a few sentences:

- The draft is open in the Jobs tab. Before saving, set **Schedule** to **Every hour** as a backup check. While Haruspex is open, it also looks every 5 minutes.
- The job uses the GitHub server in Settings → MCP servers, and acts as the account its token belongs to. If that server isn't set up, they add it first (see the `integrations` page).
- Once it's saved, they comment `/haruspex investigate` or `/haruspex fix`, plus any notes, on an open issue in a listed repository.
- `/haruspex fix` needs Linux or macOS with a working network sandbox.

You can't save, schedule or run the job, and you can't set up the GitHub server. The user does those.
