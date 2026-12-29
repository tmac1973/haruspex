---
title: App Toolchest
description: Connect Haruspex to App Toolchest, your own server for the web apps you build — finding it, signing in, deploying projects, and what each state means.
---

# App Toolchest

[App Toolchest](https://tmac1973.github.io/app-toolchest/) is a separate program that runs web apps on a server of yours. Each app has a preview, which every `git push` updates, and a live version, which changes when you publish. Connected to it, the agent in the Code tab can see your apps, their logs and what their previews look like, and your projects can deploy to it.

Install it yourself, on this computer or another. Haruspex uses one at a time.

## Connect it

1. Open Settings → Code → App Toolchest. Haruspex looks at `http://localhost:8080`. For a server elsewhere, type its address and click **Find**.
2. Click **Connect**, then **Sign in**. Your browser opens App Toolchest's own page.
3. Pick the apps it may use, and allow **Create new apps**.

If you already added the server in Settings → MCP servers, the button is **Use it** instead. It keeps that server's sign-in and the apps it may use.

**App Toolchest** in the MCP catalog opens the same setting. Once connected, it's listed in Settings → MCP servers, with a switch for each tool. Only Code has it until you turn on Chat or Shell; see the `mcp-servers` page.

## Start a project on it

In Code, click **New session** → **New project** and set **Deploy to** to **App Toolchest**. Pick a template and an app name, which becomes part of the app's address. **Start session** creates the app, clones its starter code into your projects folder and opens a session there. The first `git push toolchest main` already updates the preview.

**Cancel** removes the app again, unless App Toolchest had already finished it. If a step fails, **Retry** goes on from there. An app that was already created stays on the server until you delete it on App Toolchest's own pages.

## Deploy a project you already have

Set **Deploy to** under **New session** → **Existing folder**, or click **Deploy…** in an open session's header. Your files stay as they are: the app shows **Waiting for first push**, and the message box holds a request for the agent to prepare the project. Send it when ready.

The folder needs a git repository; the dialog can create an empty one. If the main branch isn't `main`, pick the **Branch** to deploy. A remote named `toolchest` from an earlier setup can be taken over, which replaces the token in it. If it goes elsewhere, rename it first.

## Publish it

The session's header shows the app, with a dot that turns green once the preview is live. Its menu opens both sites and the app's page.

**Publish** names the commit that goes live, the one it replaces and any work left out. That exact commit is built, even if you push again meanwhile, and closing the dialog doesn't stop it. If the build fails, the live site stays as it was, and **Ask the agent to fix it** puts the error in the message box for you to send.

**Reconnect** in the menu gets the project a new git token. **Disconnect project** leaves the app on the server.

## What the agent does on its own, and what it asks

Anything that only reads, such as app status, logs and screenshots, runs without a prompt.

Anything that touches a live site asks every time: publishing (`app_promote`), going back to an earlier version (`app_rollback`) or running a command in an app's container (`app_exec`, off until you switch it on). There's no **Always allow** on those prompts, and Settings → Code → **Auto-approve commands** doesn't skip them. The prompt names the exact commit and the live address. With nobody there to answer, as in a background job, it's refused.

Restarting an app, backing it up and cancelling a job ask too, unless the app is the one the session's project deploys to or the session started the job.

Some older apps keep one database for both the preview and the live site. Once such an app is published, a push that changes `pb_migrations/` or `pb_hooks/` reaches your live data, so Haruspex asks before it, and before a restart. It also asks when it can't tell what a push contains.

The agent can't create apps or fetch git tokens through these tools.

## If the address is refused

A sign-in works only at the address App Toolchest was set up with. When you enter another one, Haruspex names the right one and stops.

A server set up for `localhost`, the default, takes sign-ins only from its own computer, even when its pages open on your network. App Toolchest's [LAN access guide](https://tmac1973.github.io/app-toolchest/lan-access) says what works from other devices. To connect from another computer, the server's own address (`publicUrl` in its config) has to be an `https` one, served through a reverse proxy you run.

## What the states mean

- **Connected**: ready to use.
- **Sign in needed**: click **Sign in**. This returns when it ends.
- **Offline**: the server doesn't answer. Start it, then click **Check again**. Also check its switch in Settings → MCP servers.
- **Too old**: the server lacks the background jobs Haruspex uses. Update App Toolchest.
- **Can't create apps**: the sign-in works, but not for new apps. Allow **Create new apps** for Haruspex on App Toolchest's **Connections** page.

## Sign in again or disconnect

Signing in again can leave an older Haruspex connection on App Toolchest's **Connections** page. Removing the old one there also revokes its git tokens, so **Reconnect** the projects that used them.

**Disconnect** ends the sign-in and removes the server from Haruspex. Its entry on the **Connections** page stays, with any git tokens, until you remove it there. Your apps stay.

## On haruspex-server

Only an admin can connect App Toolchest or deploy to it, and it can't be shared with the server's other users, because its sign-in can create and publish apps. There, `localhost` means the server's computer rather than yours.
