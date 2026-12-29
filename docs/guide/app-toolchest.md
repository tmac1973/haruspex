---
title: App Toolchest
description: Connect Haruspex to App Toolchest, your own server for the web apps you build — finding it, signing in, what each state means, and disconnecting.
---

# App Toolchest

[App Toolchest](https://tmac1973.github.io/app-toolchest/) is a separate program that runs web apps on a server of yours. Each app has a preview, which every `git push` updates, and a live version, which changes when you publish. Connected to it, the agent in the Code tab can see your apps, their logs and what their previews look like, and a new project can start as an app.

You install App Toolchest yourself, on this computer or another one. Haruspex connects to one at a time.

## Connect it

1. Open Settings → Code → App Toolchest. Haruspex looks for one on this computer, at `http://localhost:8080`. For a server elsewhere, type its address and click **Find**.
2. Click **Connect**, then **Sign in**. Your browser opens App Toolchest's own page.
3. Pick the apps Haruspex may use, and allow **Create new apps**.

If you already added the server in Settings → MCP servers, the button is **Use it** instead. It keeps that server's sign-in and the apps it may use.

**App Toolchest** in the MCP catalog opens the same setting. Once connected, it's listed in Settings → MCP servers like any other, with a switch for each tool. It's offered in Code, and in neither Chat nor Shell until you turn those on; see the `mcp-servers` page.

## Start a project on it

In Code, click **New session** → **New project** and set **Deploy to** to **App Toolchest**. Pick a template and an app name, which becomes part of the app's address. **Start session** creates the app, clones its starter code into your projects folder and opens a session there. The first `git push toolchest main` already updates the preview.

**Cancel** while it works removes the app again, unless App Toolchest had already finished it. If a step fails, **Retry** goes on from there. An app that was already created stays on the server, and the dialog says so. Delete it on App Toolchest's own pages if you don't want it.

On a server with users, only an admin sees **Deploy to**.

## Publish it

The session's header shows the app, with a dot that turns green once the preview is live. Its menu opens both sites and the app's page.

**Publish** names the commit that goes live, the one it replaces and any work left out. That exact commit is built, even if you push again meanwhile, and closing the dialog doesn't stop it. If the build fails, the live site stays as it was, and **Ask the agent to fix it** puts the error in the message box for you to send.

**Reconnect** in the menu gets the project a new git token. **Disconnect project** leaves the app on the server.

## What the agent does on its own, and what it asks

Looking is free: app status, logs, screenshots and everything else that only reads runs without a prompt.

Anything that touches a live site asks every time. That covers the agent publishing (`app_promote`), going back to an earlier version (`app_rollback`) and running a command in an app's container (`app_exec`, off until you switch it on). There's no **Always allow** on those prompts, and Settings → Code → **Auto-approve commands** doesn't skip them. The prompt names the exact commit and the live address. When nobody is there to answer, as in a background job, the call is refused.

Restarting an app, backing it up and cancelling a job ask too, unless the app is the one the session's project deploys to or the session started the job.

Some older apps keep one database for both the preview and the live site. Once such an app is published, a push that changes `pb_migrations/` or `pb_hooks/` reaches your live data, so Haruspex asks before it, and before a restart. It also asks when it can't tell what a push contains.

The agent can't create apps or fetch git tokens through these tools.

## If the address is refused

A sign-in works only at the address App Toolchest was set up with. When you enter another one, Haruspex names the right one and stops.

A server set up for `localhost`, the default, takes sign-ins only from its own computer, even when its pages open on your network. App Toolchest's [LAN access guide](https://tmac1973.github.io/app-toolchest/lan-access) says what works from other devices. To connect from another computer, the server's own address (`publicUrl` in its config) has to be an `https` one, served through a reverse proxy you run.

If the connected address is plain `http` on another computer, the setting reminds you that the traffic isn't encrypted.

## What the states mean

- **Connected**: ready to use.
- **Sign in needed**: click **Sign in**. This returns when a sign-in ends.
- **Offline**: the server doesn't answer. Start it, then click **Check again**. It also says so when you've turned the server off in Settings → MCP servers.
- **Too old**: the server lacks the background jobs Haruspex uses. Update App Toolchest.
- **Can't create apps**: the sign-in works, but not for new apps. Allow **Create new apps** for Haruspex on App Toolchest's **Connections** page.

## Sign in again or disconnect

Signing in again can leave an older Haruspex connection on App Toolchest's **Connections** page. You can remove the old one there. That also revokes the git tokens it was given, so a project that still pushes with one needs a new token.

**Disconnect** ends the sign-in and removes the server from Haruspex. Its entry on the **Connections** page stays, with any git tokens, until you remove it there. Your apps stay on the server, running as before.

## On haruspex-server

Only an admin can connect App Toolchest, and it can't be shared with the server's other users, because its sign-in can create and publish apps. There, `localhost` means the server's computer rather than yours.
