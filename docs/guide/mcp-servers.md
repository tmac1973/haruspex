---
title: MCP servers
description: Give the assistant tools from other software with MCP servers, from the catalog, on this computer or hosted by a service you sign in to.
---

# MCP servers

MCP servers give the assistant tools from other software: GitHub, Notion, Blender, a browser and more. Haruspex runs local ones with its own Node and Python. All are in Settings → MCP servers, and none run until you add one.

## Add an MCP server

- **Add from the catalog** opens a list you can search and filter by what adding takes: **Runs on this computer** (GitHub, Google Drive & Sheets, Browser (Playwright)), **Sign in** (Notion, Linear, Sentry, Suno and GitHub (sign in), hosted by the service, nothing installed) or **Needs an app** (Blender, Godot). Each shows its setup first.
- **Add a server on this computer** runs an MCP program you already have.
- **Add a remote server** connects to a server's URL, on your network or on the internet. Paste a token if the service gives you one.

**Stop** disconnects a running server. **Enabled** acts at once: off stops it, on starts it.

Each server has **Tools**, a switch per tool. Catalog servers start with a recommended set on; others all off. Tools marked "asks first" ask before they run. Each tool uses context unless tools load when needed (`tool-loading`). Pictures a tool returns reach models that read images.

**Available in** chooses where a server's tools are offered: **Chat** (on), **Code** (on) and **Shell (Full access)** (off; Read-only Shell never uses MCP tools). A Code session can override **Code** in its header's **Extras** menu; read-only sessions only run read-only tools. Subtasks and background jobs get MCP tools only when allowlisted. Home's GitHub cards and Code's PR badge use GitHub whatever these say. Turns started from Remote control follow the same switches.

**Edit** changes a local server's program, arguments and secrets; a blank secret is kept. Home's GitHub card uses the GitHub server and its token's access (`home` page).

**Blender and Godot** need the app running with its MCP addon; the card says when it is "not connected". Blender's addon goes to the newest Blender you've opened.

## Manage servers from Remote control

From a browser on Remote control, or `haruspex-server`, Settings → MCP servers adds, sets up, starts, stops, signs in to and removes catalog and remote servers on the host; tokens are saved, never shown. File steps, **Update** and servers on this computer need the app.

## Sign in to a hosted server

A server that wants you to sign in, such as Notion, Linear, Sentry or Suno, shows **Sign in** when it starts. Your browser opens the service's page; approve Haruspex there. Haruspex keeps the sign-in in its secret store and renews it. If a sign-in stops working, the card shows **Sign in** again.

From another device's browser, the page opens in a new tab. If the service sends that tab to a `127.0.0.1` page that won't load (GitHub (sign in), your own app), paste its address into the card and click **Finish**.

**Sign out** and **Remove** also end Haruspex's access at the service when it allows that (Notion, Linear and Sentry do). Haruspex then checks the old sign-in stopped working. If it didn't, the card says so; remove Haruspex in the service's own settings. Suno is one of these, and has no page to remove it from.

Some services don't let apps register themselves: Asana, HubSpot and Box. For those, **Sign in** opens **Your own app** on the card. Register an app in the service's developer settings with the redirect URL shown there, then enter its client ID, its client secret if it has one, and the port. **Stop using it** goes back to Haruspex registering itself.

## Choose how to connect GitHub

The catalog has two GitHub servers, and they offer the same tools:

- **GitHub (sign in)** is the easiest: approve Haruspex on GitHub's page. GitHub asks for full access to your private repositories, since it has no read-only choice; only read-only tools start on. An organisation that limits third-party apps must approve Haruspex first. GitHub doesn't let Haruspex end its access: after **Sign out**, remove Haruspex under GitHub's Settings → Applications.
- **GitHub** runs on this computer with a token you create. A fine-grained token can be read-only and limited to the repositories you pick.

Home's GitHub cards, filing issues from a notebook, GitHub request jobs and a Code session's pull request use whichever is turned on; with both on, the token one. With GitHub (sign in), a new issue's label list is empty: the hosted server can't list a repository's labels.

## Update an MCP server

When a release brings a newer version of a catalog server, its card shows **Update**. The old version works until you click it. It keeps setup, sign-ins and tool switches, and resets **Always allow**. Playwright downloads its browser again (about 200 MB). If the new version won't start, the old one returns. It waits for a running tool. A version Haruspex knows is unsafe won't start; its card says why, and Update fixes it.

## Test a web app in a browser

**Browser (Playwright)** from the catalog lets the assistant open pages in a headless Chromium, use them, and read their console and network requests. It reaches `localhost`, so the Code tab can test the app it builds; 3D pages use your GPU. Files you ask for go to the working folder; its own go to `.haruspex/playwright/`. It closes after 5 idle minutes. Setup downloads its own Chromium (400 MB); it never uses your browser or logins.

Its tools are on by default. Reading a page, its console and requests, screenshots, and opening a page on `localhost` run without asking; the rest ask first, and **Always allow** stops asking for that tool.

## What it doesn't do

- A hosted server's tools send what the assistant gives them to that service, parts of your conversation included.
- Haruspex doesn't install the apps Blender's and Godot's servers bridge to.
- A hand-added server's tools all start off.
- Figma's remote server doesn't work yet.
