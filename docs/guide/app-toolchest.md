---
title: App Toolchest
description: Connect Haruspex to App Toolchest, your own server for the web apps you build — finding it, signing in, deploying projects, and what each state means.
---

# App Toolchest

[App Toolchest](https://tmac1973.github.io/app-toolchest/) is a separate program that runs web apps on a server of yours. Each app has a preview, which every push updates, and a live version, for what you publish. The Code tab's agent can see your apps, logs and previews, and your projects can deploy there.

It can be on this computer or another, at a name, or an IP address if it gives each app a port. Haruspex uses one at a time.

## Connect it

1. Open Settings → Code → App Toolchest. It looks at `http://localhost:8080`. For a server elsewhere, type its address and click **Find**.
2. Click **Connect**, then **Sign in**. Your browser opens App Toolchest's own page.
3. Pick the apps it may use, and allow **Create new apps**.

If it's already in Settings → MCP servers, **Use it** keeps its sign-in and apps. Once connected, it's listed there with a switch for each tool. Only Code has it until you turn on Chat or Shell.

## Start a project on it

In Code, click **New session** → **New project** and set **Deploy to** to **App Toolchest**. Pick a template and an app name. **Start session** creates the app and opens a session in a clone of its starter code.

**Cancel** removes the app again, unless it was already finished. If a step fails, **Retry** goes on from there.

**Open your app** clones the code of an app you have into a new project.

## Deploy a project you already have

Set **Deploy to** under **New session** → **Existing folder**, or click **Deploy…** in an open session's header. The app shows **Waiting for first push**, and the message box asks the agent to prepare the project.

The folder needs a git repository, which the dialog can create. If the main branch isn't `main`, pick the **Branch** to deploy. A `toolchest` remote from an earlier setup can be taken over. If it goes elsewhere, rename it.

## Push to the preview

The agent can push. To do it yourself, click the app in the session's header, then **Push…**. Files that look like secrets (`.env`) or are over 50 MB stay out. A push never overwrites newer commits on the app.

## Publish it

The session's header shows the app, with a dot that turns green once the preview is live. Its menu opens both sites and the app's page.

**Publish** names the commit that goes live and any work left out. If the build fails, the live site stays as it was, and **Ask the agent to fix it** puts the error in the message box.

**Reconnect** gets the project a new git token. **Disconnect project** leaves the app on the server.

## What the agent does on its own, and what it asks

Anything that only reads, such as logs and screenshots, runs without a prompt.

Anything that touches a live site asks every time: publishing (`app_promote`), going back to an earlier version (`app_rollback`) or running a command in an app's container (`app_exec`, off until you switch it on). No setting skips those prompts, and with nobody to answer, it's refused.

Restarting an app, backing it up and cancelling a job ask too, unless the app is the one the session's project deploys to or the session started the job.

Some older apps keep one database for both the preview and the live site. Once such an app is published, a push that changes `pb_migrations/` or `pb_hooks/` reaches your live data, so Haruspex asks before it, before a restart, and when it can't tell what a push contains.

## If it asks about a certificate

App Toolchest usually signs its own certificate. Compare the fingerprint shown with the one its installer printed, or on its `/certificate` page. If they match, click **Trust and connect**.

## If the address is refused

A sign-in works only at the address App Toolchest was set up with. **Use this address** switches to the right one. A server set up for `localhost` takes sign-ins only from its own computer, until you give it [network access](https://tmac1973.github.io/app-toolchest/network).

If the server moves, disconnect, connect to the new address, then **Reconnect** each project. Haruspex checks that it's the same server or app first.

## What the states mean

- **Connected**: ready to use.
- **Sign in needed**: click **Sign in**. This returns when it ends.
- **Offline**: start the server and click **Check again**, or check its switch in Settings → MCP servers.
- **Certificate changed**: compare the new fingerprint before you trust it, then **Reconnect** your projects.
- **Too old**: update App Toolchest.
- **Can't create apps**: the sign-in works, but not for new apps. Allow **Create new apps** on App Toolchest's **Connections** page.

## Sign in again or disconnect

Signing in again can leave an older connection on App Toolchest's **Connections** page. Removing it revokes its git tokens, so **Reconnect** the projects that used them.

**Disconnect** ends the sign-in and removes the server from Haruspex. Your apps stay, and so do its git tokens until you remove its entry on the **Connections** page.

## On haruspex-server

Only an admin can connect App Toolchest. `localhost` is the server's computer, or its container. [The setup page](https://github.com/tmac1973/haruspex/blob/main/docs/app-toolchest-server.md) covers both programs.

Others may deploy once an admin ticks **May deploy** for them in Settings → Users. Each sees and changes only their own apps, up to **Apps per person** in Settings → Code → App Toolchest (5 at first). Haruspex pushes for them, so they need no shell, except to add npm packages.

The list there shows every app and its owner. **Give to…** hands one to someone else, who then uses **Open your app**. The old owner loses access at once. When someone loses **May deploy**, their apps stay online with the admins, and ticking it again doesn't return them. **Replacing its git token…** ends once App Toolchest answers.
