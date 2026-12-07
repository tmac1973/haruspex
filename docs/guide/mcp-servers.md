---
title: MCP servers
description: Give the assistant tools from other software with MCP servers, from the catalog, on this computer or hosted by a service you sign in to.
---

# MCP servers

MCP servers give the assistant tools from other software: GitHub, Notion, Blender, a browser and more. Haruspex runs local ones with its own Node and Python. All are in Settings → MCP servers, and none run until you add one.

## Add an MCP server

- **Add from the catalog** opens a list you can search and filter by what adding takes: **Runs on this computer** (GitHub, Google Drive & Sheets, Browser (Playwright)), **Sign in** (Notion, Linear, Sentry, Suno and GitHub (sign in), hosted by the service, nothing installed) or **Needs an app** (Blender, Godot). Each says its setup before you add it.
- **Add a server on this computer** runs an MCP program you already have.
- **Add a remote server** connects to a server's URL, on your network or on the internet. Paste a token if the service gives you one. Otherwise leave it blank.

**Stop** disconnects a running server, and **Enabled** takes effect at once: off stops it, on starts it.

Each server has **Tools**, a switch per tool. Catalog servers start with a recommended set on; others all off. Tools marked "asks first" ask before they run. Turn off tools you don't need; each uses context unless tools load when needed (`tool-loading` page). Pictures a tool returns reach models that read images.

Each card's **Available in** checkboxes choose where that server's tools are offered by default: **Chat** (on), **Code** (on) and **Shell (Full access)** (off; Read-only Shell never uses MCP tools). Any Code session can override the **Code** defaults in its header's **Extras** menu (for all master-enabled servers, applying from the next message and copied on fork); read-only Code sessions only run tools marked read-only. Delegated Code subtasks and unattended background jobs don't get MCP tools unless allowlisted. Home's GitHub cards and Code's PR badge keep using GitHub while it is enabled regardless of these switches. Turns started from Remote control follow the same switches.

**Edit** changes a local server's program, arguments and secrets; a blank secret is kept. Home's GitHub card uses the GitHub server and its token's access (`home` page).

**Blender and Godot** need the app running with its MCP addon. The card says when it is "not connected"; **Check again** retries.

## Sign in to a hosted server

A server that wants you to sign in, such as Notion, Linear, Sentry or Suno, shows **Sign in** when it starts. Your browser opens the service's page; approve Haruspex there and it connects. Haruspex keeps the sign-in in its secret store and renews it on its own.

**Sign out** and **Remove** also end Haruspex's access at the service when it allows that (Notion, Linear and Sentry do). Haruspex then checks the old sign-in really stopped working. If the service doesn't allow it, or kept it working anyway, the card says so, and you remove Haruspex in the service's own settings. Suno is one of these, and has no page to remove it from.

Some services don't let apps register themselves: Asana, HubSpot and Box. For those, **Sign in** opens **Your own app** on the card. Register an app in the service's developer settings with the redirect URL shown there, then enter its client ID, its client secret if it has one, and the port. **Stop using it** goes back to Haruspex registering itself.

## Choose how to connect GitHub

The catalog has two GitHub servers, and they offer the same tools:

- **GitHub (sign in)** is the easiest: approve Haruspex on GitHub's page. GitHub asks for full access to your private repositories, since it has no read-only choice; only read-only tools start on. An organisation that limits third-party apps must approve Haruspex first. GitHub doesn't let Haruspex end its access: after **Sign out**, remove Haruspex under GitHub's Settings → Applications.
- **GitHub** runs on this computer with a token you create. A fine-grained token can be read-only and limited to the repositories you pick.

Home's GitHub cards, filing issues from a notebook, GitHub request jobs and a Code session's pull request use whichever is turned on; with both on, the token one. With GitHub (sign in), a new issue's label list is empty: the hosted server can't list a repository's labels.

Figma's remote server doesn't work with Haruspex yet.

## Update an MCP server

When a release brings a newer version of a catalog server, its card shows **Update**. The old version works until you click it. It keeps setup files, sign-ins and tool switches, and resets **Always allow**. Playwright downloads its browser again (about 200 MB); Godot's addon is replaced in each project. If the new version won't start, the old one comes back. It waits for a running tool. A version Haruspex knows is unsafe won't start; its card says why, and Update fixes it.

## Test a web app in a browser

**Browser (Playwright)** from the catalog lets the assistant open pages in a headless Chromium, use them, and read their console and network requests. It reaches `localhost`, so the Code tab can test the app it builds; 3D pages use your GPU. A screenshot, page result or other file it names is saved in the working folder; files it names itself, such as its console log, are copied to `.haruspex/playwright/` there, which git ignores. The browser closes after 5 idle minutes. Setup downloads its own Chromium (400 MB). It never uses your own browser or logins.

Its tools are on by default. Reading a page, its console and requests, screenshots, and opening a page on `localhost` run without asking; the rest ask first, and **Always allow** stops asking for that tool.

## What it doesn't do

- A hosted server's tools send what the assistant gives them to that service, parts of your conversation included.
- Haruspex doesn't install the apps Blender's and Godot's servers bridge to.
- A hand-added server's tools all start off.
