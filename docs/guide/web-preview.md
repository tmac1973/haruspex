---
title: Web preview
description: Show a web page the Code tab's agent made in a preview window that reloads as it changes, at phone, tablet or full width, and let the agent look at that window and read the page's console.
---

# Web preview

The Web preview helper shows an HTML page from a Code session's folder in a window of its own, with its CSS, scripts and images. It's on by default.

## See a page the agent made

Ask for a mockup or a page as usual ("mock up a sign-up page in `site/`"). When the agent has written it, it calls `show_preview` and the session's preview window opens on it. The window reloads by itself whenever a file the page loaded changes: an edit by the agent, a command it ran, or your own edit in an editor window.

Each session has one preview window. Previewing another page in the same session shows it in that window.

## Open a preview yourself

A **Preview** button sits beside `.html` files the agent names in its answers, on the diff card of an `.html` file it wrote, and on each "Previewed" step where the agent showed you a page. Click it to open the page in the session's preview window, or bring that window forward. That is also how you get a preview back after closing its window.

## Check a page at phone or tablet width

The toolbar above the page has:

- the file's path (hover for its address);
- **Reload**, to load the page again;
- **Phone** (390 pixels wide), **Tablet** (820) and **Full** (the window's width). The window remembers your choice;
- **Open in browser**, to open the same address in your web browser.

The window follows the app's zoom (see the `shortcuts` page), so the page is zoomed by the same amount.

## Let the agent see the page

The agent can check its own work in the preview window, with nothing to install:

- `preview_screenshot` takes a picture of the page as you see it in the window, at the width you picked, once the page has loaded. It needs a model that can see images. The picture also shows in the step, so you see what the agent saw.
- `preview_console` reads what the page logged since it last loaded: console messages, uncaught errors, rejected promises and files that failed to load.

To click, type or scroll in the page, the agent still needs **Browser (Playwright)**, installed from Settings → MCP servers → Add from the catalog (see the `mcp-servers` page). It opens the same address without asking you, in a browser of its own, which doesn't follow your Phone or Tablet width.

## How the page is served

Haruspex serves the session's folder at a private address on this computer only (`http://127.0.0.1:…`), with a random part no other program knows. The page runs apart from the app and can't reach Haruspex itself. It can still load scripts and fonts from the internet, like any web page.

Each HTML page gets one extra `<script>` tag at the top of its head. That script sends what the page logs back to the preview server, for `preview_console`, and does nothing else. Your file on disk doesn't change. **Open in browser** shows the page with the tag too.

The address works while the preview window is open. Closing the window stops serving the folder; the next preview gets a new address.

## Turn it off

Switch off Settings → Code → Helpers → Web preview, or untick it in a session's **Extras** menu. The agent then has no `show_preview` and the **Preview** buttons go away.

## What it doesn't do

- No dev servers: it serves files as they are, with no build step, so a page that needs `npm run dev` won't work. Ask the agent to start the dev server and open its address in your browser instead.
- Nothing outside the session's folder, and no hidden files (names starting with a dot, such as `.env`).
- Only `.html` and `.htm` pages open with `show_preview` or **Preview**; links inside a page can reach the folder's other files.
- Not for a session on another computer, or one in a WSL folder.
- Not viewable from the web page for Settings → Remote control: a turn sent from there opens the window on this computer. On haruspex-server there is no window: the step's **Preview** button opens the page in a new browser tab, and `preview_screenshot` and `preview_console` aren't offered.
- `preview_screenshot` shows only what fits in the window. It doesn't scroll down to take the whole page.
- A page with a strict Content-Security-Policy of its own can block the console script, and then `preview_console` sees nothing.
- On Windows, a frame the page embeds from another site, such as a video or a map, shows only if that site allows embedding in a cross-origin isolated page. Many don't, and the frame stays blank.
- No `file://` pages in the agent's browser: it opens the preview address instead, so it can't check how a page behaves opened straight from disk.
- Not in Chat, the Shell or subtasks.
