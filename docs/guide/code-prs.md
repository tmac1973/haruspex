---
title: Pull requests in Code sessions
description: The PR badge in a Code session's header — finding and linking a pull request, what the badge shows, auto-merge, Auto-fix, notifications, browsers, and what it doesn't do.
---

# Pull requests in Code sessions

A Code session can follow the GitHub pull request for its branch. Its header shows the PR's number and whether its checks pass. For sessions in general, see the `code-sessions` page.

## See the PR a session opened

After each turn, Haruspex looks for an open PR on github.com whose branch is the session's branch. When it finds one, the badge **#123** appears after the branch name. Nothing happens on the repository's default branch, or in a folder whose `origin` isn't on github.com.

A session follows one PR. It keeps that PR until the PR is merged or closed, or until you pick **Unlink**, even when you switch branch.

Haruspex reads GitHub with your own `gh`, run where the session's git runs (inside the distro for a WSL session). If `gh` isn't installed or signed in, it uses the GitHub MCP server instead, when that is running (see the `mcp-servers` page). With neither, no PR is found, and **Link PR…** says why.

## Link a PR by hand

When the header shows **Link PR…**, click it, paste the PR's address (`https://github.com/owner/repo/pull/123`) and press **Link**. The PR must be in the session folder's own repository and still open; otherwise one line says why not.

## What the badge shows

The dot is the PR's state, worst first:

- purple: merged;
- grey, number struck through: closed;
- amber: it conflicts with its base branch;
- red: a check failed;
- grey: checks are running, or there are none yet;
- green: every check passed.

Point at the badge for the PR's title, state, source (`gh` or the MCP server) and last check. A faded dot means the last check couldn't reach GitHub; the tooltip says why.

Click the badge for **Open on GitHub**, **Auto-merge**, **Auto-fix**, the failing checks (click one to open its log on GitHub), and **Unlink**.

## Merge it when the checks pass

Tick **Auto-merge** in the badge's menu and GitHub merges the PR once its required checks pass, using the first method the repository allows: squash, then a merge commit, then rebase. A **⇣** after the number shows it is on. Untick it to turn it off. It's GitHub's own auto-merge, so a change on github.com shows here too, and it works while Haruspex is closed.

When the base branch merges through a merge queue, the item reads **Merge queue** and adds the PR to the queue or takes it out.

It needs `gh` signed in: over the GitHub MCP server the item is greyed out. On GitHub, the repository must allow it: its Settings → General → **Allow auto-merge**. A PR that can already be merged has nothing to wait for, so the item says to merge it on GitHub.

## Let the session fix it

Tick **Auto-fix** in the badge's menu and the session fixes its own PR. When a check fails, the PR gets a merge conflict, or someone comments, the session starts a turn of its own once it is idle. That turn opens with a message marked `[Auto-fix]` that lists what went wrong, with the failing lines and end of each failed check's log (up to three), and each new comment. The agent then fixes it, commits and pushes. It takes on failures the PR already has, too.

The turn follows the session's usual rules: Settings → Code → **Max steps per task**, and the approval prompt for risky commands. When an Auto-fix turn waits for your approval, a notification says so. Auto-fix doesn't restart a turn you stopped, and waits until you send the session something. If the session's sub-tab is closed, Haruspex opens it in the background without switching to it.

Each problem gets a few tries: Settings → Code → **Auto-fix tries**, 3 by default. A turn that pushes nothing counts as one. When a problem is still there after that many turns, Auto-fix turns itself off and a notification names it. The badge's menu then lists what is left under **Waiting**. Tick **Auto-fix** again for more tries. Comments don't count towards the limit.

Auto-fix needs push access to the PR's branch, so the item is greyed out on someone else's PR. It works over `gh` or the GitHub MCP server. It turns itself off once the PR is merged or closed.

## How often it checks

Haruspex checks a PR every minute while its checks run, and for half an hour after anything changes. After that it checks every five minutes. It also checks when the window gets focus and after a turn that ran `git push` or `gh pr`, and keeps checking while hidden to the tray.

## Get told when it changes

Haruspex sends a desktop notification when a PR:

- is merged, or closed without merging;
- passes every check;
- fails a check (it names the first one);
- gets a merge conflict;
- gets a comment from anyone but you, bots included.

With Auto-fix on, the last three don't notify; the session wakes instead. A merge or close wakes no turn; the next turn is told.

Each comes once: a check that keeps failing on the same push doesn't notify again, nor do comments already there when the PR is linked. Your desktop's notification settings turn them off.

## Use it from a browser

On Remote control or Haruspex Server, the badge and its menu work as in the window. The computer running Haruspex reads GitHub and runs Auto-fix. A browser gets no notifications.

## What it doesn't do

- Auto-fix replies to a comment in the session, not on GitHub, when it shouldn't act on it alone.
- Over the GitHub MCP server, a failed check can be hidden by another workflow's newer job of the same name, unless that server's `actions` toolset is on. `gh` shows both.
- It only knows github.com, not GitHub Enterprise, GitLab or other forges.
- It doesn't check while Haruspex is closed or the computer sleeps. It catches up when the app starts again.
- A session on another computer shows no badge here. That computer's Haruspex follows its PR.
