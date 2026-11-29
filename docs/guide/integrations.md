---
title: Integrations
description: Connect email, calendars and contacts, MCP servers like GitHub or Blender, and screen capture. All off by default.
---

# Integrations

Email, calendars and contacts, MCP servers, and screen capture. All are off until set up: email and calendar in Settings → Integrations, MCP in Settings → MCP servers, screen capture in Settings → Screen.

## Connect an email account

Go to Settings → Integrations → Email and click **Add email account**. With it on, the assistant can read your mail; with **Allow sending** on, it can draft mail for you to review and send, and Chat and Notebooks can email what they show. See the `email` page for setup, what is sent and the size limit.

## Connect calendars and contacts

Settings → Integrations → Calendar & Contacts. Access is read-only: the assistant can list and search events and look up contacts, but never changes anything.

- **Sign in with Google** opens Google in your browser. **Remove** also revokes access at Google.
- **Add a server account** is for CalDAV/CardDAV servers such as Nextcloud, Fastmail, iCloud, Radicale, Baikal and Synology. Enter your address or server URL, username and app password, then **Check** lists your calendars and address books. If your server is not found, fill in **Calendar URL** or **Contacts URL** by hand.
- **Add a calendar link** takes an iCal address (`https://…` or `webcal://…`). One link is one calendar, with no contacts. Anyone with the link can read the calendar, so Haruspex stores it like a password.

To find the link:

- **Google Calendar:** Settings → your calendar → Integrate calendar → **Secret address in iCal format**.
- **Outlook:** Settings → Calendar → Shared calendars → Publish a calendar, then copy the ICS link.
- **iCloud:** share the calendar as a Public Calendar and copy its link.

## Add an MCP server

MCP servers give the assistant tools from other software. Haruspex runs them with its own Node and Python. In Settings → MCP servers:

- **Add from the catalog** opens a list you can search and filter by what adding takes: **Runs on this computer** (GitHub, Google Drive & Sheets, Browser (Playwright)), **Sign in** (Notion, hosted by the service, nothing installed) or **Needs an app** (Blender, Godot). Each says its setup before you add it.
- **Add a server on this computer** runs an MCP program you already have.
- **Add a remote server** connects to a server's URL, on your network or on the internet. Paste a token if the service gives you one. Otherwise leave it blank.

A server that wants you to sign in, such as Notion, Linear, Sentry or Suno, shows **Sign in** when it starts. Your browser opens the service's page; approve Haruspex there and it connects. Haruspex keeps the sign-in in its secret store and renews it on its own. **Sign out** and **Remove** also end Haruspex's access at the service when it allows that (Notion, Linear and Sentry do); if it doesn't, the card says so, and you remove Haruspex in the service's own settings. Services that need your own registered app (GitHub, Asana, HubSpot, Box) and Figma's remote server don't work this way yet.

**Stop** disconnects a running server, and **Enabled** takes effect at once: off stops it, on starts it.

Each server has **Tools**, a switch per tool. Catalog servers start with a recommended set on; others all off. Tools marked "asks first" ask before they run. Turn off tools you don't need; each uses context. Pictures a tool returns reach models that read images.

**Edit** changes a local server's program, arguments and secrets; a blank secret is kept. Home's GitHub card uses the GitHub server and its token's access (`home` page).

**Blender and Godot** need the app running with its MCP addon. The card says when it is "not connected"; **Check again** retries.

## Update an MCP server

When a release brings a newer version of a catalog server, its card shows **Update**. The old version works until you click it. It keeps setup files, sign-ins and tool switches, and resets **Always allow**. Playwright downloads its browser again (about 200 MB); Godot's addon is replaced in each project. If the new version won't start, the old one comes back. It waits for a running tool. A version Haruspex knows is unsafe won't start; its card says why, and Update fixes it.

## Test a web app in a browser

**Browser (Playwright)** from the catalog lets the assistant open pages in a headless Chromium, use them, and read their console and network requests. It reaches `localhost`, so the Code tab can test the app it builds; 3D pages use your GPU. A screenshot it names is saved in the working folder. The browser closes after 5 idle minutes. Setup downloads its own Chromium (400 MB). It never uses your own browser or logins.

Its tools are on by default. Reading a page, its console and requests, screenshots, and opening a page on `localhost` run without asking; the rest ask first, and **Always allow** stops asking for that tool.

## Let the assistant see your screen

The camera button in the chat box attaches a screenshot of the screen, one window, or a region you drag out. To let the assistant take one when you ask, turn on Settings → Screen → **Let the assistant take a screenshot when you ask it to**. It captures once per request, never watches your screen, and needs a model that reads images.

Haruspex asks first (**Ask before each screenshot**) and hides while it captures. Asked for a window, the assistant gets the one you were using; on Linux outside KDE Plasma, the whole screen.

On Linux your desktop asks once whether Haruspex may take screenshots. On KDE Plasma, **Window…** turns the cursor into a crosshair: click the window, or press Escape. Elsewhere on Linux, and in the AppImage, **Window…** works like **Region…**. On macOS and Windows, **Window…** lists your windows. On macOS, grant Screen Recording in System Settings first.
