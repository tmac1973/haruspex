---
title: Web preview
description: Show a web page the Code tab's agent made in a preview window that reloads as it changes, at phone, tablet or full width. The agent can look at it, read it and its console, and click in it.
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

On Linux with two GPUs, Haruspex draws on the one your monitors are plugged into. If 3D pages are slow with monitors on both, start Haruspex with `DRI_PRIME` set to the GPU you want (such as `pci-0000_03_00_0`).

## Preview from a browser

In a browser, on Remote control or Haruspex Server, every **Preview** button opens the page in a new tab. Reload the tab yourself after a change. The tab's address needs no sign-in, so don't share it: it lasts until Haruspex restarts, or a day after the session last used it. The agent can't look at the page in your tab.

## Let the agent see the page

The agent can check its own work in the preview window, with nothing to install:

- `preview_screenshot` takes a picture of the page as you see it in the window, at the width you picked, once the page has loaded. It needs a model that can see images. The picture also shows in the step, so you see what the agent saw.
- `preview_console` reads what the page logged since it last loaded: console messages, uncaught errors, rejected promises and files that failed to load.
- `preview_read` reads the page as text: its headings, text, links and form fields, each link and control with a number the agent can point at.
- `preview_act` clicks, types, presses a key, picks an option or scrolls, in the window you're looking at. When a click leads to another page, it waits for that page to load.

You see everything the agent does in the window, and it sees what you do there, so leave the window alone while it works.

## How the page is served

For the preview window, Haruspex serves the session's folder at a private address on this computer only (`http://127.0.0.1:…`), with a random part no other program knows. The page runs apart from the app and can't reach Haruspex itself. It can still load scripts and fonts from the internet, like any web page.

Each HTML page gets one extra `<script>` tag at the top of its head. That script sends what the page logs back to the preview server, for `preview_console`. In the preview window it also does the agent's actions and keeps animation at full speed, and nothing else. The copy **Open in browser** opens takes no actions. Your file on disk doesn't change. **Open in browser** shows the page with the tag too.

The window's address works while it is open. Closing the window stops serving the folder; the next preview gets a new address.

## Turn it off

Switch off Settings → Code → Helpers → Web preview, or untick it in a session's **Extras** menu. The agent then has no `show_preview` and the **Preview** buttons go away.

## What it doesn't do

- No dev servers: it serves files as they are, with no build step, so a page that needs `npm run dev` won't work. Ask the agent to start the dev server and open its address in your browser instead.
- Nothing outside the session's folder, and no hidden files (names starting with a dot, such as `.env`).
- Only `.html` and `.htm` pages open with `show_preview` or **Preview**; links inside a page can reach the folder's other files.
- Not for a session on another computer, or one in a WSL folder.
- A page opened from a browser can't use `localStorage` or cookies.
- `preview_screenshot` shows only what fits in the window. The agent scrolls with `preview_act` to see the rest.
- A page with a strict Content-Security-Policy of its own can block the script, and then `preview_console`, `preview_read` and `preview_act` don't work.
- The agent's clicks and keys come from a script, not a real mouse or keyboard. File pickers, fullscreen, autoplay and some focus behaviour don't work as they do for you, and typing replaces a field's value rather than pressing each key. For a real browser, install **Browser (Playwright)** from Settings → MCP servers → Add from the catalog (see the `mcp-servers` page).
- On Windows, a frame the page embeds from another site, such as a video or a map, shows only if that site allows embedding in a cross-origin isolated page. Many don't, and the frame stays blank.
- No `file://` pages in the agent's browser: it opens the preview address instead, so it can't check how a page behaves opened straight from disk.
- Not in Chat, the Shell, or subtasks of a turn you start in the window.
