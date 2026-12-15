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

From a browser on haruspex-server, **Sign in with Google** opens Google in a new tab. After you allow access, that tab ends on a `127.0.0.1` page that doesn't load: copy its address from the address bar, paste it into the box under the button, and click **Finish**. A server set up with a Google client of its own brings you back by itself, with nothing to paste.

## Add an MCP server

MCP servers give the assistant tools from other software, from a catalog, from this computer, or hosted by a service you sign in to. See the `mcp-servers` page.

## Let the assistant see your screen

The camera button in the chat box attaches a screenshot of the screen, one window, or a region you drag out. To let the assistant take one when you ask, turn on Settings → Screen → **Let the assistant take a screenshot when you ask it to**. It captures once per request, never watches your screen, and needs a model that reads images.

Haruspex asks first (**Ask before each screenshot**) and hides while it captures. Asked for a window, the assistant gets the one you were using; on Linux outside KDE Plasma, the whole screen.

On Linux your desktop asks once whether Haruspex may take screenshots. On KDE Plasma, **Window…** turns the cursor into a crosshair: click the window, or press Escape. Elsewhere on Linux, and in the AppImage, **Window…** works like **Region…**. On macOS and Windows, **Window…** lists your windows. On macOS, grant Screen Recording in System Settings first.
