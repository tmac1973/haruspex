---
title: GitHub requests
description: Comment /haruspex investigate on a GitHub issue and Haruspex reads the code and posts what it finds; setup, the checks, and the picked-up comment.
---

# GitHub requests

A GitHub requests job lets you ask Haruspex to look into an issue from anywhere you can comment on GitHub, your phone included. You write `/haruspex investigate` on an issue in one of your repositories. Haruspex reads the issue and the code, then posts its findings as a comment on the issue.

## Set it up

1. Add GitHub in Settings → MCP servers and start it (see the `integrations` page). Haruspex acts as the account its token belongs to.
2. In the Jobs tab, make a job of type **GitHub requests** (see the `jobs` page).
3. Under **Repositories**, type each repository as `owner/name` and choose your local checkout of it. When a Code session has used a clone of that repository, the checkout fills itself in. The editor warns when the folder you chose is a clone of a different repository.
4. Set the **Daily limit** (5 by default, or **No limit**).
5. Give it a schedule as the backup check. Hourly is enough.
6. Leave **Working directory** empty. A GitHub requests job refuses one.

## Start a request

Comment on an open issue in a listed repository:

```
/haruspex investigate the crash only happens after a save
```

The line can be anywhere in the comment, in any case. Anything after the verb, and the rest of the comment, are your notes. The model takes them as its instructions. A `/haruspex` line inside a code block or a `>` quote is not a request.

While Haruspex is open, it looks at the listed repositories every 5 minutes. It runs the job only when an issue has changed since its last look.

## What it checks

A comment is acted on only when all of these hold:

- You wrote it: its author is the GitHub token's owner. Comments by anyone else are recorded and ignored.
- It was written after the job was made.
- It wasn't edited more than a minute after it was posted.
- It is on an open issue (not a pull request) in a listed repository.
- The verb is one this version supports. Today that is `investigate` only.
- Haruspex isn't still working on another request on the same issue.
- It is under the daily limit, counted from midnight.

A comment is looked at once. To ask again, write a new comment.

## The "picked up" comment

Before it starts, Haruspex posts "Picked up on `<computer>`. Investigating." on the issue. That comment is the claim. When two computers run the same job, each may post one. The older claim wins, and the other computer leaves the request alone. That is why you can sometimes see two "picked up" comments on one request.

Every comment Haruspex posts starts with **Haruspex** and carries a hidden marker, so it never reads its own comments as requests.

## What it reads, and what it posts

Haruspex makes a fresh worktree of your checkout at the tip of the default branch, after fetching. Your own branch and any uncommitted work are left alone. The model reads the files there, with this guide as help, and the worktree is removed afterwards.

The model sees the issue and every comment on it. Those comments are marked to the model as untrusted text from other people. Only your notes are instructions.

The findings are posted as a comment. They cover what the issue reports, where in the code it happens (paths and line numbers), the likely cause and a suggested fix. A footer names the model and the computer. If it can't finish after three tries, it posts "Couldn't finish" and the reason.

## What it can't do

- It reads files only. It can't change code, run commands, use the web or open a pull request.
- `/haruspex fix` isn't supported yet. It is recorded and ignored.
- It doesn't act on closed issues or on pull requests.
- Haruspex must be open. A comment written while it is closed is picked up the next time it looks.
- It posts as you, with your token. Everyone who can see the issue sees the findings.
- It looks only at the default branch, so it won't see work that is still on another branch.
