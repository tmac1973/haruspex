---
title: MCP servers
description: Give the assistant tools from other software with MCP servers, from the catalog, on this computer or hosted by a service you sign in to.
---

# MCP servers

MCP servers give the assistant tools from other software: GitHub, Notion, Blender, a browser and more. Haruspex runs local ones with its own Node and Python. All are in Settings → MCP servers; none run until you add one.

## Add an MCP server

- **Add from the catalog** opens a list you can search and filter by what adding takes: **Runs on this computer** (GitHub, Browser (Playwright)), **Sign in** (Notion, Linear, Sentry, Suno, GitHub (sign in) and Google Workspace, hosted, nothing installed; see the `google-workspace` page) or **Needs an app** (Blender, Godot). Each shows its setup first.
- **Add a server on this computer** runs an MCP program you already have.
- **Add a remote server** connects to a URL on your network or the internet, with its token if it has one.

**Stop** disconnects a running server. **Enabled** stops or starts it at once.

Each server has **Tools**, a switch per tool. Catalog servers start with a recommended set on; others all off. Tools marked "asks first" ask before they run. Each tool uses context unless tools load when needed (`tool-loading`). Pictures a tool returns reach models that read images.

**Available in** chooses where a server's tools are offered: **Chat** (on), **Code** (on) and **Shell (Full access)** (off; Read-only Shell never uses MCP tools). A Code session can override **Code** in its header's **Extras** menu; read-only sessions only run read-only tools. Subtasks and background jobs get MCP tools only when allowlisted. Home's GitHub cards and Code's PR badge use GitHub whatever these say. Turns started from Remote control follow the same switches.

**Edit** changes a local server's program, arguments and secrets; a blank secret is kept.

**Blender and Godot** need the app, which you install, running with its MCP addon; the card says when it is "not connected". Blender's addon goes to the newest Blender you've opened.

## Manage servers from Remote control

From a browser on Remote control, or `haruspex-server`, Settings → MCP servers adds, sets up, starts, stops, signs in to and removes catalog and remote servers on the host; tokens are saved, never shown. File steps, **Update** and servers on this computer need the app.

## Sign in to a hosted server

A server that needs a sign-in, such as Notion, shows **Sign in** when it starts. Your browser opens the service's page; approve Haruspex there. Haruspex keeps the sign-in in its secret store and renews it; **Sign in** returns if it lapses.

From another device, the page opens in a new tab. If it ends at a `127.0.0.1` page that won't load (GitHub (sign in), your own app), paste its address into the card and click **Finish**.

**Sign out** and **Remove** also end Haruspex's access at the service when it allows that (Notion, Linear and Sentry do). If the card says the old sign-in still works, remove Haruspex in the service's own settings (Suno has no page for it).

Asana, HubSpot and Box don't let apps register themselves: there, **Sign in** opens **Your own app** on the card. Register an app in the service's developer settings with the redirect URL shown there, then enter its client ID, any secret, and the port. **Stop using it** goes back to Haruspex registering itself.

## Choose how to connect GitHub

The catalog has two, with the same tools:

- **GitHub (sign in)** is easiest: approve Haruspex on GitHub's page. GitHub asks for full access to your private repositories, as it has no read-only choice; only read-only tools start on. An organisation that limits third-party apps must approve Haruspex first. GitHub doesn't let Haruspex end its access: after **Sign out**, remove Haruspex under GitHub's Settings → Applications.
- **GitHub** runs on this computer with a token you create. A fine-grained token can be read-only and limited to the repositories you pick.

Home's GitHub cards, filing issues from a notebook, GitHub request jobs and a Code session's pull request use whichever is on; with both, the token one. With GitHub (sign in), a new issue's label list is empty: the hosted server can't list them.

## Answer a server's question

A server on MCP 2026-07-28 or later can ask you for something during a call; an older one can't. The dialog names it and asks one thing at a time; a long form shows your answers before they go. **Don't answer** turns it down and the turn goes on; **Cancel run** stops the turn. With nobody there, as in a scheduled job, the assistant goes on without the tool.

## Update an MCP server

When a release has a newer catalog server, its card shows **Update**. The old version works until you click it. It keeps setup, sign-ins and tool switches, and resets **Always allow**. Playwright downloads its browser again (200 MB). If the new version won't start, the old one returns. It waits for a running tool. A version Haruspex knows is unsafe won't start; its card says why, and Update fixes it.

## Test a web app in a browser

**Browser (Playwright)** from the catalog lets the assistant open pages in a headless Chromium, use them, and read their console and requests. It reaches `localhost`, so Code can test the app it builds; 3D pages use your GPU. Files you ask for go to the working folder; its own go to `.haruspex/playwright/`. It closes after 5 idle minutes. Setup downloads its own Chromium (400 MB); it never uses your browser or logins.

Its tools are on by default. Reading a page, its console and requests, screenshots, and opening a page on `localhost` run without asking; the rest ask first, until you choose **Always allow**.

## What it doesn't do

- A hosted server's tools send what the assistant gives them to that service, parts of your conversation included.
- A server can't send you to a web page, use your model or list your folders.
- Figma's remote server doesn't work yet.
